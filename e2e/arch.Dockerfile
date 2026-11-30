FROM archlinux:base AS machine
RUN pacman -Syu --noconfirm --needed base-devel git sudo chezmoi rust uv dconf openssh \
 && rm -rf /var/cache/pacman/pkg/*

COPY arch-packages /build
RUN useradd -m builder && chown -R builder /build \
 && for dir in /build/*/*/; do (cd "$dir" && runuser -u builder -- makepkg --nodeps); done \
 && mkdir /repo /aur /local \
 && cp /build/repo/*/*.pkg.tar.zst /repo && cp /build/aur/*/*.pkg.tar.zst /aur \
 && cp /build/local/*/*.pkg.tar.zst /local \
 && repo-add -q /repo/fleettest.db.tar.gz /repo/*.pkg.tar.zst \
 && userdel -r builder && rm -rf /build \
 && printf '\n[fleettest]\nSigLevel = Never\nServer = file:///repo\n' >> /etc/pacman.conf \
 && pacman -Sy

COPY crates /crates
RUN cd /crates/hello && git init -q -b main && git add -A \
 && git -c user.name=Me -c user.email=me@example.com commit -qm hello \
 && git checkout -qb loud && sed -i 's/"hello"/"HELLO"/' src/main.rs \
 && git -c user.name=Me -c user.email=me@example.com commit -qam loud && git checkout -q main

COPY bin/systemctl bin/loginctl bin/hostnamectl bin/yay /usr/local/sbin/
RUN touch /var/log/systemctl.log && chmod 666 /var/log/systemctl.log

FROM machine
COPY fleet /var/lib/mothership/fleet
COPY chezmoi/workstation.toml /tmp/chezmoi.toml
COPY recovery.txt /tmp/recovery.txt
COPY signing signing.pub recovery-signing /tmp/
COPY ssh ssh.pub /tmp/
COPY anchor.sh /tmp/anchor.sh
RUN useradd -m -G wheel -s /bin/bash me \
 && chown me /tmp/recovery-signing && chmod 600 /tmp/recovery-signing \
 && install -D -m 600 /tmp/signing /etc/mothership/signing \
 && install -d -o me -g me -m 700 /home/me/.ssh \
 && install -o me -g me -m 600 /tmp/ssh /home/me/.ssh/id_ed25519 \
 && install -o me -g me -m 644 /tmp/ssh.pub /home/me/.ssh/id_ed25519.pub \
 && install -o me -g me -m 600 /tmp/recovery.txt /home/me/recovery.txt \
 && install -m 440 /var/lib/mothership/fleet/types/workstation/etc/sudoers.d/wheel /etc/sudoers.d/wheel \
 && printf 'name = "machine"\n' | install -D -m 644 /dev/stdin /etc/mothership/machine.toml \
 && printf 'type = "workstation"\nsigns = "everything"\n\n[keys]\nsigning = "%s"\n\n[users.me]\nssh = "%s"\n' \
    "$(cut -d' ' -f1,2 /tmp/signing.pub)" "$(cut -d' ' -f1,2 /tmp/ssh.pub)" \
    | install -D -m 644 /dev/stdin /var/lib/mothership/fleet/machines/machine.toml \
 && chown -R me:me /var/lib/mothership/fleet \
 && cd /var/lib/mothership/fleet \
 && runuser -u me -- git init -q -b main \
 && runuser -u me -- git add -A \
 && runuser -u me -- git -c user.name=Me -c user.email=me@example.com -c gpg.format=ssh \
    -c user.signingkey=/tmp/recovery-signing commit -S -q -m "The fleet" \
 && install -d -o me -g me /srv/fleet.git \
 && runuser -u me -- git init -q --bare /srv/fleet.git \
 && runuser -u me -- git remote add origin /srv/fleet.git \
 && runuser -u me -- git push -q -u origin main \
 && /tmp/anchor.sh \
 && runuser -u me -- install -D -m 644 /tmp/chezmoi.toml /home/me/.config/chezmoi/chezmoi.toml \
 && cd / && runuser -u me -- env HOME=/home/me chezmoi apply
USER me
WORKDIR /home/me
ENV HOME=/home/me USER=me
