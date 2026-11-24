#!/usr/bin/env bash
# Build everything and (re)install the hub service. Run from ~/daemons.
set -euo pipefail
cd "$(dirname "$0")/.."
export NVM_DIR="$HOME/.config/nvm"; . "$NVM_DIR/nvm.sh" >/dev/null
. "$HOME/.cargo/env"

(cd web && npm ci --no-audit --no-fund && npm run build)
cargo build --release -j 2

sudo install -m 755 target/release/hub /usr/local/bin/hub
sudo rm -rf /usr/local/share/hub/web.new
sudo mkdir -p /usr/local/share/hub
sudo cp -r web/dist /usr/local/share/hub/web.new
sudo rm -rf /usr/local/share/hub/web && sudo mv /usr/local/share/hub/web.new /usr/local/share/hub/web
sudo install -m 644 deploy/hub.service /etc/systemd/system/hub.service
if [ ! -f /etc/hub/env ]; then
  sudo install -d -m 700 /etc/hub
  sed "s/^HOOK_SECRET=.*/HOOK_SECRET=$(head -c 24 /dev/urandom | base64 | tr -d '/+=')/" deploy/hub.env.example \
    | sudo tee /etc/hub/env >/dev/null
  sudo chmod 600 /etc/hub/env
  echo "Created /etc/hub/env with a random HOOK_SECRET"
fi
sudo systemctl daemon-reload
sudo systemctl enable hub >/dev/null
sudo systemctl restart hub
sleep 1
systemctl --no-pager --lines=5 status hub
