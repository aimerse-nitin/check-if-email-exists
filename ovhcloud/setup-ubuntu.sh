#!/usr/bin/env bash
set -euo pipefail

# Idempotent bootstrap for check-if-email-exists OVHcloud worker on Ubuntu 24.04 / 26.04 LTS.
# Contains zero secrets — reads runtime settings from .env in this directory.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

echo "==> Installing required packages (docker, ufw, dnsutils, netcat-openbsd)..."
sudo apt-get update -y
sudo apt-get install -y git ufw dnsutils netcat-openbsd curl ca-certificates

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
sudo ufw allow 22/tcp
sudo ufw allow 80/tcp
sudo ufw allow 443/tcp
sudo ufw --force enable
sudo ufw status verbose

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
