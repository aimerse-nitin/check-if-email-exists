# OVHcloud APAC (`VPS-2` Singapore / `VPS-1` India) Deployment Stack

This directory packages the `check-if-email-exists` Rust backend (`reacher_backend`) for deployment on **OVHcloud APAC Standard VPS** (`Singapore SGP VPS-2` or `Mumbai YNM VPS-1`) behind Caddy HTTPS and a source-IP allowlist.

Full step-by-step instructions and prerequisites are documented in [../docs/ovhcloud-india-deployment.md](../docs/ovhcloud-india-deployment.md).

## Quick Start on OVH VPS (Ubuntu 24.04 / 26.04 LTS)

```bash
cd ovhcloud
cp .env.example .env
# Edit .env with your real values (never commit .env!)
./setup-ubuntu.sh
docker compose logs -f
```
