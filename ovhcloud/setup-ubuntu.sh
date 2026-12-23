#!/usr/bin/env bash
set -euo pipefail

# Idempotent bootstrap for check-if-email-exists OVHcloud worker on Ubuntu 24.04 / 26.04 LTS.
# Contains zero secrets — reads runtime settings from .env in this directory.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

echo "==> Installing required packages (docker, ufw, fail2ban, unattended-upgrades, dnsutils, netcat-openbsd)..."
sudo apt-get update -y
sudo apt-get install -y git ufw fail2ban unattended-upgrades dnsutils netcat-openbsd curl ca-certificates

if ! command -v docker >/dev/null 2>&1; then
  sudo apt-get install -y docker.io
fi

if ! docker compose version >/dev/null 2>&1; then
  # Ubuntu 24.04/26.04 ships docker-compose-v2; Docker CE repos ship docker-compose-plugin
  sudo apt-get install -y docker-compose-plugin || sudo apt-get install -y docker-compose-v2
fi

sudo systemctl enable --now docker
if id -nG "$USER" | grep -qwv docker; then
  sudo usermod -aG docker "$USER" || true
fi

echo "==> Checking outbound Port 25 and Spamhaus DNSBL cleanliness..."
if nc -zv -w5 gmail-smtp-in.l.google.com 25; then
  echo "OK: Outbound Port 25 is open."
else
  echo "ERROR: Outbound Port 25 to gmail-smtp-in.l.google.com:25 failed."
  echo "       If you are on a standard VPS (not Local Zone), open an OVHcloud support ticket to unblock Port 25."
  exit 1
fi

PUBLIC_IPV4="$(curl -4 -fsS https://ifconfig.me || true)"
if [[ -n "$PUBLIC_IPV4" ]]; then
  REVERSED_IP="$(awk -F. '{print $4"."$3"."$2"."$1}' <<<"$PUBLIC_IPV4")"
  DNSBL_RESULT="$(dig +short "${REVERSED_IP}.zen.spamhaus.org" || true)"
  if [[ -n "$DNSBL_RESULT" ]]; then
    echo "WARNING: IP ${PUBLIC_IPV4} returned Spamhaus DNSBL entries:"
    echo "$DNSBL_RESULT"
  else
    echo "OK: IP ${PUBLIC_IPV4} is clean on zen.spamhaus.org."
  fi
fi

echo "==> Configuring UFW firewall..."
sudo ufw default deny incoming
sudo ufw default allow outgoing
sudo ufw delete allow 22/tcp >/dev/null 2>&1 || true
sudo ufw limit 22/tcp
sudo ufw allow 80/tcp
sudo ufw allow 443/tcp
sudo ufw --force enable
sudo ufw status verbose

echo "==> Configuring SSH, Fail2ban, unattended-upgrades, and kernel sysctl hardening..."
cat <<'EOF' | sudo tee /etc/sysctl.d/99-hardening.conf >/dev/null
net.ipv4.tcp_syncookies = 1
net.ipv4.conf.all.accept_redirects = 0
net.ipv4.conf.default.accept_redirects = 0
net.ipv6.conf.all.accept_redirects = 0
net.ipv6.conf.default.accept_redirects = 0
net.ipv4.conf.all.send_redirects = 0
net.ipv4.conf.default.send_redirects = 0
net.ipv4.conf.all.accept_source_route = 0
net.ipv6.conf.all.accept_source_route = 0
net.ipv4.icmp_echo_ignore_broadcasts = 1
net.ipv4.conf.all.rp_filter = 1
EOF
sudo sysctl --system >/dev/null

SSH_PASS_AUTH="yes"
if [[ -s "/home/${USER}/.ssh/authorized_keys" ]]; then
  SSH_PASS_AUTH="no"
  echo "OK: SSH public key detected; disabling SSH PasswordAuthentication."
else
  echo "WARNING: /home/${USER}/.ssh/authorized_keys is empty; keeping PasswordAuthentication enabled with Fail2ban."
  echo "         Add your SSH public key to ~/.ssh/authorized_keys and re-run setup-ubuntu.sh to lock SSH to keys only."
fi

cat <<EOF | sudo tee /etc/ssh/sshd_config.d/99-hardening.conf >/dev/null
PermitRootLogin no
MaxAuthTries 3
LoginGraceTime 20
PermitEmptyPasswords no
PasswordAuthentication ${SSH_PASS_AUTH}
KbdInteractiveAuthentication no
PubkeyAuthentication yes
X11Forwarding no
AllowAgentForwarding no
AllowTcpForwarding no
ClientAliveInterval 300
ClientAliveCountMax 2
AllowUsers ${USER}
EOF
sudo sshd -t
sudo systemctl reload ssh || sudo systemctl restart ssh

cat <<'EOF' | sudo tee /etc/fail2ban/jail.d/99-sshd.conf >/dev/null
[sshd]
enabled = true
port = ssh
backend = auto
maxretry = 3
findtime = 10m
bantime = 24h
bantime.increment = true
EOF
sudo systemctl enable --now fail2ban
sudo systemctl restart fail2ban
sudo dpkg-reconfigure -f noninteractive unattended-upgrades >/dev/null 2>&1 || true

if [[ ! -f .env ]]; then
  echo "ERROR: $SCRIPT_DIR/.env does not exist yet."
  echo "       Run: cp .env.example .env && nano .env"
  exit 1
fi

if grep -Eq 'REPLACE_WITH_|example\.com|203\.0\.113\.10' .env; then
  echo "ERROR: .env still contains placeholder values (REPLACE_WITH_*, example.com, or 203.0.113.10)."
  echo "       Edit .env with real domain, AWS Coolify IP, and secret before starting."
  exit 1
fi

set -a
# shellcheck disable=SC1091
source .env
set +a

if [[ -n "$PUBLIC_IPV4" ]]; then
  PTR_RECORD="$(dig +short -x "$PUBLIC_IPV4" | sed 's/\.$//' || true)"
  if [[ -n "$PTR_RECORD" && "$PTR_RECORD" != "$RCH__HELLO_NAME" ]]; then
    echo "WARNING: PTR for ${PUBLIC_IPV4} is '${PTR_RECORD}', expected '${RCH__HELLO_NAME}'."
    echo "         Update Reverse DNS (PTR) in OVHcloud Control Panel so remote MTAs don't reject EHLO."
  elif [[ -n "$PTR_RECORD" ]]; then
    echo "OK: PTR (${PTR_RECORD}) matches RCH__HELLO_NAME."
  fi
fi

echo "==> Starting Reacher + Caddy stack..."
sudo docker compose up -d
sudo docker compose ps
