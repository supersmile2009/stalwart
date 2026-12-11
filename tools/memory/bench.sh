#!/usr/bin/env bash
# bench.sh NAME IMAGE CPUS PLAN: a production-like Stalwart in a local container, with memory at each step.
# PLAN is a stalwart-cli plan (ndjson) of the settings to test. Steps: apply the plan, train the classifier on 600
# generated messages, restart, hold an IMAP IDLE connection open, deliver 80 messages, wait. Needs Docker network
# $NETWORK (default memnet) with internet access, and the stalwart-cli and python:3.12-slim images.
set -u
here=$(dirname "$(realpath "$0")"); n=$1; img=$2; cpus=$3; plan=$(realpath "$4")
work=$(mktemp -d); chmod 755 "$work"; cp "$plan" "$work/plan.ndjson"; chmod 644 "$work/plan.ndjson"
M() { bash "$here/mem.sh" "$n" | cut -d' ' -f1; }
C() { docker run --rm -i --network container:$n -v "$work":/w:ro -e STALWART_URL=http://127.0.0.1:8080 -e STALWART_USER=admin \
  -e STALWART_PASSWORD=bench-only-pw ghcr.io/stalwartlabs/cli:latest "$@" </dev/null 2>&1; }
docker rm -f "$n" >/dev/null 2>&1; docker volume rm "$n-e" "$n-d" >/dev/null 2>&1
docker run --rm -u 0 --entrypoint sh -v "$n-e":/e -v "$n-d":/d "$img" -c \
  'echo "{\"@type\":\"Sqlite\",\"path\":\"/var/lib/stalwart/data.sqlite\"}" > /e/config.json; chown -R 2000:2000 /e /d'
# Same entrypoint as production: transparent huge pages off for the process.
docker run -d --name "$n" --hostname mail.bench.test --network "${NETWORK:-memnet}" --cpuset-cpus "$cpus" --memory 256m \
  -v "$n-e":/etc/stalwart -v "$n-d":/var/lib/stalwart -e STALWART_RECOVERY_ADMIN=admin:bench-only-pw \
  --entrypoint perl "$img" -e 'syscall(157, 41, 1, 0, 0, 0); exec @ARGV' /usr/local/bin/stalwart --config /etc/stalwart/config.json >/dev/null
sleep 25
C apply --file /w/plan.ndjson | tail -1
# The test sends many messages from one address: throttles off for the test only.
for id in $(C query MtaInboundThrottle | awk 'NR>1{print $1}'); do C update MtaInboundThrottle "$id" --json '{"enable":false}' >/dev/null; done
docker restart "$n" >/dev/null; sleep 30
ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$n")
chmod 777 "$work"
docker run --rm --network container:$n -v "$here":/s:ro -v "$work":/w python:3.12-slim sh -c \
  "python /s/learn.py 127.0.0.1 600 /w/learn.ndjson && chmod 644 /w/learn.ndjson"
C apply --file /w/learn.ndjson | tail -1
C create Task --json '{"@type":"SpamFilterMaintenance","maintenanceType":"train","status":{"@type":"Pending"}}' | tail -1; sleep 60
docker restart "$n" >/dev/null; sleep 60; echo "### $n after start, trained: $(M) MB"
python3 "$here/idle.py" "$ip" hold & h=$!
for k in eng html ukr html; do python3 "$here/one.py" "$ip" "$k" 20; done
sleep 90; echo "### $n after 80 mails, IMAP IDLE open: $(M) MB"
sleep 300; echo "### $n 5 min later: $(M) MB, $(python3 "$here/count.py" "$ip")"; kill $h
