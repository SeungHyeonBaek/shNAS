# wsdd is one Python program (MIT); Debian does not have it.
FROM alpine:3.24@sha256:f59abe656b692d901e184be3445e084786602108599d2a51d229c0f5a48c71bf AS explorer
RUN apk add --no-cache wsdd

# The network drive (SMB) of shNAS: Samba, and what makes the NAS appear in Explorer and the Finder.
# Debian and not Alpine: Alpine builds the library that signs every SMB message without the
# processor's own AES instructions, which made the drive several times slower.
FROM debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979
# Accounts are written while the container runs, to memory: the image itself stays read-only.
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
      samba samba-vfs-modules avahi-daemon python3 iproute2 \
 && rm -rf /var/lib/apt/lists/* /etc/avahi/services/* /etc/samba/smb.conf /var/log/* \
 && groupadd -g 1000 shnas && useradd -M -u 1000 -g shnas -s /usr/sbin/nologin shnasfs \
 && mkdir -p /shares/shared /shares/homes /shares/teams /run/shnas-smb /run/network-drive \
 && chown 1000:1000 /run/shnas-smb && chmod 0770 /run/shnas-smb \
 && ln -s /run/network-drive/smb.service /run/network-drive/web.service /etc/avahi/services/ \
 && mv /etc/passwd /etc/passwd.image && ln -s /run/network-drive/passwd /etc/passwd
COPY --from=explorer /usr/bin/wsdd /usr/local/bin/wsdd
COPY deploy/samba/network_drive.py /usr/local/bin/network_drive.py
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s CMD ["python3", "/usr/local/bin/network_drive.py", "health"]
CMD ["python3", "-u", "/usr/local/bin/network_drive.py"]
