# The network drive (SMB) of shNAS: Samba, and what makes the NAS appear in Explorer and the Finder.
FROM alpine:3.24@sha256:f59abe656b692d901e184be3445e084786602108599d2a51d229c0f5a48c71bf
# Accounts are written while the container runs, to memory: the image itself stays read-only.
RUN apk add --no-cache samba-server samba-common-tools python3 wsdd avahi \
 && addgroup -g 1000 shnas && adduser -D -H -u 1000 -G shnas -s /sbin/nologin shnasfs \
 && rm -f /etc/avahi/services/* /etc/samba/smb.conf \
 && mkdir -p /shares/shared /shares/homes /shares/teams /run/shnas-smb /run/network-drive \
 && chown 1000:1000 /run/shnas-smb && chmod 0770 /run/shnas-smb \
 && ln -s /run/network-drive/smb.service /run/network-drive/web.service /etc/avahi/services/ \
 && mv /etc/passwd /etc/passwd.image && ln -s /run/network-drive/passwd /etc/passwd
COPY deploy/samba/network_drive.py /usr/local/bin/network_drive.py
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s CMD ["python3", "/usr/local/bin/network_drive.py", "health"]
CMD ["python3", "-u", "/usr/local/bin/network_drive.py"]
