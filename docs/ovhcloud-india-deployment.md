# Deploying `check-if-email-exists` on OVHcloud APAC (`VPS-2` Singapore / `VPS-1` India)

This guide covers deploying `check-if-email-exists` as the Port-25 SMTP verification worker for **GoVerifyNow-v1** on **OVHcloud APAC** (**Singapore `SGP` `VPS-2`** or **Mumbai `YNM` `VPS-1`**), with zero secrets committed to Git.

---

## 1. What We Require From You (Checklist)

Before running the production cutover between **AWS Coolify (`GoVerifyNow-v1`)** and **OVHcloud (`check-if-email-exists`)**, prepare these items:

1. **OVHcloud Standard VPS (`VPS-1` or `VPS-2`):**
   * Product: **Standard VPS** on **Ubuntu 24.04 LTS or Ubuntu 26.04**:
     * `VPS-1` (2 vCores, 4 GB RAM, 40 GB NVMe, 500 GB/mo APAC traffic) — if available in **Mumbai (`YNM`)** or **Singapore (`SGP`)**.
     * `VPS-2` (4 vCores, 8 GB RAM, 75 GB NVMe, 1 TB/mo APAC traffic) — recommended fallback in **Singapore (`SGP`)** when Mumbai / `VPS-1` is out of stock.
   * **CRITICAL — Avoid the Spain Local Zone Trap:** When `VPS-1` is out of stock globally, OVH's configurator falls back to **Spain (`EU-SOUTH-LZ-MAD`)**, which is a **Local Zone**. Do **not** order OVH *Public Cloud* (Port 25 blocked by default) and do **not** order any *Local Zone* (Port 25 **permanently blocked** with no unblock option).
   * Collect: **OVH VPS Public IPv4**.
2. **AWS Coolify Box Public IP:**
   * Run `curl -s ifconfig.me` on the AWS EC2 server hosting `GoVerifyNow-v1`.
   * Collect: **AWS Coolify Elastic IP / Public IPv4** (used in OVH Caddy `ALLOWED_CLIENT_IPS` — space-separated if multiple Coolify hosts need access).
3. **DNS Records (at your DNS provider, e.g. Cloudflare):**
   * `A` record ONLY: `<WORKER_DOMAIN>` (e.g. `ovh-mx1.yourdomain.com`) $\rightarrow$ `<OVH_VPS_IP>` (**DNS only / grey cloud**, NOT proxied, so Caddy issues TLS directly and restricts `remote_ip` accurately).
   * Do **not** add an `AAAA` record for `<WORKER_DOMAIN>` unless your AWS Coolify box's IPv6 CIDR is also included in `ALLOWED_CLIENT_IPS`, otherwise IPv6 traffic would fail Caddy's IP allowlist check.
   * `A` record: `<HELLO_DOMAIN>` (can be the same hostname, e.g. `verify-mx1.yourdomain.com`) $\rightarrow$ `<OVH_VPS_IP>`.
   * Ensure your `RCH__FROM_EMAIL` domain (e.g. `yourdomain.com`) has a valid SPF record (`v=spf1 ... ip4:<OVH_VPS_IP> ...`) so remote MTAs don't reject `MAIL FROM`.
4. **Reverse DNS (PTR) in OVHcloud Control Panel:**
   * Set PTR for `<OVH_VPS_IP>` to `<HELLO_DOMAIN>` (must match `RCH__HELLO_NAME`).
5. **Generated Shared Secret:**
   * Run `openssl rand -hex 32` once locally to generate `RCH__HEADER_SECRET`. (This same value goes into Coolify as `OVH_WORKER_SECRET`.)

---

## 2. Step-by-Step OVHcloud Setup

### Step 1: Provision & SSH Into OVH VPS

```bash
ssh ubuntu@<OVH_VPS_IP>
```

### Step 2: Verify Outbound Port 25 & IP Reputation Immediately

```bash
# 1. Confirm Port 25 is open (should succeed with SMTP 220 banner or connection succeeded)
nc -zv -w5 gmail-smtp-in.l.google.com 25

# 2. Check Spamhaus DNSBL cleanliness (reverse your OVH IP octets: e.g. 1.2.3.4 -> 4.3.2.1)
dig +short <REVERSED_OVH_IP>.zen.spamhaus.org
# Empty output = clean IP. Any 127.0.0.x output = IP is pre-blacklisted.
```

> If `nc` times out on a standard `SGP`/`YNM` VPS, open an OVHcloud Manager support ticket requesting outbound Port 25 unblock for SMTP verification before proceeding.

### Step 3: Set Reverse DNS (PTR) in OVHcloud Manager

1. Open **OVHcloud Control Panel** $\rightarrow$ **Bare Metal / VPS** $\rightarrow$ **IP**.
2. Click `...` next to your OVH VPS IPv4 $\rightarrow$ **Modify Reverse DNS**.
3. Enter your hostname (e.g., `verify-mx1.yourdomain.com`) and save.
4. Verify DNS propagation:
   ```bash
   dig +short -x <OVH_VPS_IP>
   ```

### Step 4: Install Docker & Configure UFW Firewall

```bash
sudo apt-get update && sudo apt-get install -y git docker.io ufw dnsutils netcat-openbsd
sudo apt-get install -y docker-compose-plugin || sudo apt-get install -y docker-compose-v2
sudo systemctl enable --now docker

# Firewall policy
sudo ufw default deny incoming
sudo ufw default allow outgoing
sudo ufw allow 22/tcp

# HTTP (80) & HTTPS (443) for Caddy ACME + TLS.
# Caddy enforces ALLOWED_CLIENT_IPS at L7; you can also restrict 443 to AWS IP via UFW after cert issue:
sudo ufw allow 80/tcp
sudo ufw allow 443/tcp
sudo ufw enable
sudo ufw status verbose
```

> **Extra Tightening (Optional):** Once Caddy obtains its initial Let's Encrypt certificate on port 443, you may replace `ufw allow 443/tcp` with `sudo ufw allow from <AWS_COOLIFY_PUBLIC_IP> to any port 443 proto tcp` and keep port 80 open only for ACME renewals (or use Cloudflare DNS challenge).

### Step 5: Clone This Fork & Configure `ovhcloud/.env`

```bash
sudo mkdir -p /opt/check-if-email-exists
sudo chown $USER:$USER /opt/check-if-email-exists
git clone https://github.com/aimerse-nitin/check-if-email-exists.git /opt/check-if-email-exists
cd /opt/check-if-email-exists/ovhcloud
cp .env.example .env
nano .env
```

Set your real values in `/opt/check-if-email-exists/ovhcloud/.env` (never commit `.env`):

```env
WORKER_DOMAIN=ovh-mx1.yourdomain.com
ALLOWED_CLIENT_IPS=<AWS_COOLIFY_PUBLIC_IP>/32
RCH__BACKEND_NAME=ovh-sg-vps2
RCH__HELLO_NAME=verify-mx1.yourdomain.com
RCH__FROM_EMAIL=bounce-check@yourdomain.com
RCH__HEADER_SECRET=<YOUR_64_CHAR_HEX_SECRET>
RCH__SMTP_TIMEOUT=12

# Server-side throttle on /v1/check_email (Days 1-3 warm-up: 10/min, 400/hr, 8000/day)
RCH__THROTTLE__MAX_REQUESTS_PER_SECOND=1
RCH__THROTTLE__MAX_REQUESTS_PER_MINUTE=10
RCH__THROTTLE__MAX_REQUESTS_PER_HOUR=400
RCH__THROTTLE__MAX_REQUESTS_PER_DAY=8000
```

### Step 6: Start the Worker (or Run `./setup-ubuntu.sh`)

You can run `./setup-ubuntu.sh` after creating `.env` (it automates Steps 2, 4, and 6), or start directly:

```bash
cd /opt/check-if-email-exists/ovhcloud
docker compose up -d
docker compose logs -f
```

*(Optional — Building from Rust source on the VPS instead of `reacherhq/backend:latest`)*:
On an 8 GB RAM `VPS-2`, building from source works directly. On a 4 GB RAM `VPS-1`, first add 4 GB swap so Cargo doesn't OOM:
```bash
sudo fallocate -l 4G /swapfile && sudo chmod 600 /swapfile && sudo mkswap /swapfile && sudo swapon /swapfile
```
Then comment out `image:` and uncomment `build:` in `ovhcloud/docker-compose.yml`, and run `docker compose up -d --build`.

---

## 3. Verification Tests

Run from **your AWS Coolify EC2 server**:

```bash
# 1. Confirm /version responds over HTTPS (note: Caddy allows ONLY your AWS IP)
curl -fsS https://ovh-mx1.yourdomain.com/version

# 2. Confirm unauthenticated request is rejected
curl -i -X POST https://ovh-mx1.yourdomain.com/v1/check_email \
  -H "Content-Type: application/json" \
  -d '{"to_email":"test@gmail.com"}'

# 3. Confirm authenticated Port 25 + throttling works on /v1/check_email
curl -sS -X POST https://ovh-mx1.yourdomain.com/v1/check_email \
  -H "Content-Type: application/json" \
  -H "x-reacher-secret: <YOUR_64_CHAR_HEX_SECRET>" \
  -d '{"to_email":"nonexistent-check-998877@gmail.com"}'
```

Run from **any other machine** (e.g. your laptop) to verify the IP allowlist:
```bash
curl -i https://ovh-mx1.yourdomain.com/version
# Expected: HTTP 403 Forbidden from Caddy
```

---

## 4. Protecting Against OVH Vade Secure Auto-Blocks

1. Always let `GoVerifyNow-v1` call **`POST /v1/check_email`** (not `/v0/check_email`), because `check-if-email-exists` enforces `[throttle]` strictly on `/v1/*` routes.
2. Start at `MAX_REQUESTS_PER_MINUTE=10`, `MAX_REQUESTS_PER_HOUR=400`, `MAX_REQUESTS_PER_DAY=8000` for the first 3 days, then raise to `15/min`, `600/hr`, and `12000/day`.
3. Never point external apps directly at the OVH VPS — always send traffic through `GoVerifyNow-v1` on AWS Coolify so dead domains, syntax errors, disposables, and cached lookups never reach OVH.
