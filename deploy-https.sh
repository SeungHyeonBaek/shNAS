#!/usr/bin/env bash
set -euo pipefail

DOMAIN="${NAS_DOMAIN:-shnas.kro.kr}"
UPSTREAM="${NAS_UPSTREAM:-127.0.0.1:56531}"
CONF="/etc/nginx/sites-available/${DOMAIN}"
ENABLED="/etc/nginx/sites-enabled/${DOMAIN}"

resolved="$(getent ahostsv4 "$DOMAIN" | awk 'NR==1 {print $1}')"
public_ip="$(curl -fsS https://api.ipify.org)"
if [[ -z "$resolved" || "$resolved" != "$public_ip" ]]; then
  echo "DNS 오류: $DOMAIN은 ${resolved:-미설정}, 서버 공인 IP는 $public_ip입니다." >&2
  exit 1
fi

sudo tee "$CONF" >/dev/null <<NGINX
server {
    listen 80;
    listen [::]:80;
    server_name $DOMAIN;

    client_max_body_size 10G;
    proxy_request_buffering off;
    add_header Strict-Transport-Security "max-age=31536000; includeSubDomains" always;
    add_header X-Content-Type-Options "nosniff" always;
    add_header X-Frame-Options "DENY" always;
    add_header Referrer-Policy "no-referrer" always;

    location / {
        proxy_pass http://$UPSTREAM;
        proxy_http_version 1.1;
        proxy_set_header Host \$host;
        proxy_set_header X-Real-IP \$remote_addr;
        proxy_set_header X-Forwarded-For \$proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto \$scheme;
        proxy_read_timeout 3600s;
        proxy_send_timeout 3600s;
    }
}
NGINX
sudo ln -sfn "$CONF" "$ENABLED"
sudo nginx -t
sudo systemctl reload nginx

sudo certbot --nginx --non-interactive --agree-tos --register-unsafely-without-email \
  --redirect --keep-until-expiring -d "$DOMAIN"
sudo nginx -t
sudo systemctl reload nginx
sudo systemctl enable --now certbot.timer

curl -fsS "https://$DOMAIN/api/health"
echo
echo "HTTPS 배포 완료: https://$DOMAIN"
