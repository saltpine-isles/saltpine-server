#!/bin/bash
# Your own Saltpine server on Google's free machine. In Google Cloud Shell:
#   bash google-cloud.sh                     friends open https://<the address it prints>
#   bash google-cloud.sh islands.example.org friends open that name, which you then point at the address
# Run again, it carries on where it stopped and makes nothing twice; a machine from before learns how the newest version
# starts. It asks for the word that players enter once, and for the admins' word.
set -euo pipefail
P=$(gcloud config get-value project 2>/dev/null || true) NAME=${1:-} R=us-east1 Z=us-east1-b
[ -n "$P" ] || { echo 'Choose a project first: gcloud config set project YOUR-PROJECT'; exit 1; }
[[ $NAME =~ ^([A-Za-z0-9-]+(\.[A-Za-z0-9-]+)+)?$ ]] || { echo 'That is not a name like islands.example.org'; exit 1; }
g(){ gcloud --project "$P" --quiet "$@"; }
has(){ g "$@" >/dev/null 2>&1; }
D=$(mktemp -d); trap 'rm -rf "$D"' EXIT
echo "· turning on Compute Engine (a minute or two the first time)"
g services enable compute.googleapis.com
# choose FILE WHOSE: asks for a word, twice, and keeps it in FILE
choose(){
 local a b
 while :; do
  read -rsp "Choose the word $2 enter (8 or more letters, digits, . _ or -; it stays hidden as you type): " a </dev/tty; echo
  [[ $a =~ ^[A-Za-z0-9._-]{8,64}$ ]] || { echo "Not that one: 8 to 64 letters, digits, . _ or -"; continue; }
  [ ! -f "$D/word" ] || [ "$a" != "$(cat "$D/word")" ] || { echo "That is the players' word already"; continue; }
  read -rsp "Once more: " b </dev/tty; echo; [ "$a" = "$b" ] && break; echo "They differ. Again."
 done
 printf %s "$a" >"$1"
}
if ! has compute instances describe saltpine --zone "$Z"; then
 n=$(g compute instances list --filter='machineType~e2-micro' --format='value(name)' | wc -l)
 [ "$n" = 0 ] || { echo "There is an e2-micro in this project already: a second one costs about 10 dollars a month. Stopped."; exit 1; }
 choose "$D/word" players; choose "$D/admin" admins
elif ! g compute instances describe saltpine --zone "$Z" --format=json | grep -q '"key": "admin"'; then choose "$D/admin" admins
fi
cat >"$D/start.sh" <<'INNER'
#!/bin/bash
# Runs at every start of the machine: fetches the newest public Saltpine, builds it, and puts it behind Caddy with https
set -uo pipefail
meta(){ curl -sf -H 'Metadata-Flavor: Google' "http://metadata.google.internal/computeMetadata/v1/instance/$1"; }
if [ ! -f /swap ]; then fallocate -l 1G /swap && chmod 600 /swap && mkswap /swap; fi; swapon /swap 2>/dev/null
export DEBIAN_FRONTEND=noninteractive
until command -v docker >/dev/null && command -v git >/dev/null; do apt-get update -q; apt-get install -yq docker.io git unattended-upgrades || sleep 20; done
NAME=$(meta attributes/name-on-the-web); WORD=$(meta attributes/word); ADMIN=$(meta attributes/admin); IP=$(meta network-interfaces/0/access-configs/0/external-ip); export WORD ADMIN
S=/opt/saltpine
if [ -d $S/.git ]; then git -C $S pull -q --recurse-submodules && git -C $S submodule update -q --init
else until git clone -q --recurse-submodules https://github.com/saltpine-isles/saltpine-server $S; do rm -rf $S; sleep 20; done; fi
until docker image inspect saltpine-server >/dev/null 2>&1; do docker build -q -t saltpine-server $S || sleep 30; done
docker build -q -t saltpine-server $S
docker network inspect web >/dev/null 2>&1 || docker network create web
LOG="--log-opt max-size=5m --log-opt max-file=2"
docker rm -f saltpine >/dev/null 2>&1
docker run -d --name saltpine --restart unless-stopped --network web $LOG --memory 500m --read-only --cap-drop ALL --security-opt no-new-privileges:true \
 -e WORD -e ADMIN -e HOSTS="${NAME:-$IP}" -e PROXY=1 -e OFFER=above,walk,workshop,wardrobe,games -v world:/data saltpine-server
if [ -n "$NAME" ]; then printf '%s {\n reverse_proxy saltpine:8742\n}\n' "$NAME" >/etc/Caddyfile
else printf '{\n default_sni %s\n}\n%s {\n tls {\n  issuer acme {\n   profile shortlived\n  }\n }\n reverse_proxy saltpine:8742\n}\n' "$IP" "$IP" >/etc/Caddyfile; fi # certificates for bare addresses last six days; Caddy renews them
# a certificate can only be had once the name leads here, and asking too often is held against one
[ -z "$NAME" ] || until curl -s "https://dns.google/resolve?name=$NAME&type=A" | grep -qF "\"$IP\""; do echo "waiting for $NAME to lead to $IP"; sleep 20; done
docker rm -f caddy >/dev/null 2>&1
docker run -d --name caddy --restart unless-stopped --network web $LOG -p 80:80 -p 443:443 -v /etc/Caddyfile:/etc/caddy/Caddyfile:ro -v caddy:/data caddy:2-alpine
docker image prune -f >/dev/null
echo "Saltpine is up at https://${NAME:-$IP}"
INNER
echo "· a network of its own: only the web ports are open, and Google's own way in for repairs"
has compute networks describe saltpine || g compute networks create saltpine --subnet-mode=custom
has compute networks subnets describe saltpine --region $R || g compute networks subnets create saltpine --network=saltpine --region=$R --range=10.90.0.0/24
has compute firewall-rules describe saltpine-web || g compute firewall-rules create saltpine-web --network=saltpine --allow=tcp:80,tcp:443 --source-ranges=0.0.0.0/0
has compute firewall-rules describe saltpine-repairs || g compute firewall-rules create saltpine-repairs --network=saltpine --allow=tcp:22 --source-ranges=35.235.240.0/20
echo "· an address that stays"
has compute addresses describe saltpine --region $R || g compute addresses create saltpine --region=$R --network-tier=STANDARD
IP=$(g compute addresses describe saltpine --region $R --format='value(address)')
echo "· a copy of the disk every night, seven kept"
has compute resource-policies describe saltpine-nightly --region $R || g compute resource-policies create snapshot-schedule saltpine-nightly --region=$R --daily-schedule --start-time=08:00 --max-retention-days=7 --on-source-disk-delete=keep-auto-snapshots
echo "· the machine"
if ! has compute instances describe saltpine --zone "$Z"; then
 g compute instances create saltpine --zone="$Z" --machine-type=e2-micro --image-family=debian-12 --image-project=debian-cloud \
  --boot-disk-size=20GB --boot-disk-type=pd-standard --subnet=saltpine --address="$IP" --network-tier=STANDARD \
  --no-service-account --no-scopes --shielded-secure-boot --deletion-protection \
  --metadata=enable-oslogin=TRUE,name-on-the-web="$NAME" --metadata-from-file=startup-script="$D/start.sh",word="$D/word",admin="$D/admin"
 echo "The machine is there and sets itself up, which takes a good while: it builds the server on a small machine, so allow half an hour. Its address: $IP"
else
 F=startup-script="$D/start.sh"; [ ! -f "$D/admin" ] || F="$F,admin=$D/admin"
 g compute instances add-metadata saltpine --zone="$Z" --metadata-from-file="$F" ${NAME:+--metadata=name-on-the-web="$NAME"}
 echo "The machine was there already and knows how the newest version starts. It takes it when you say so:"
 echo "   gcloud compute instances reset saltpine --zone $Z"
fi
g compute disks describe saltpine --zone "$Z" --format='value(resourcePolicies)' | grep -q saltpine-nightly || g compute disks add-resource-policies saltpine --zone="$Z" --resource-policies=saltpine-nightly
echo
if [ -n "$NAME" ] && [ "$(curl -s "https://dns.google/resolve?name=$NAME&type=A" | grep -cF "\"$IP\"")" = 0 ]; then
 echo "NOW ADD THIS DNS RECORD where your domain is looked after:"
 echo "   type A    name $NAME    value $IP"
fi
echo "Then open https://${NAME:-$IP}"
