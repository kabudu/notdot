#!/bin/sh
set -eu

domain=${1:-}
shift || exit 2
mode=
rotate=false
for arg in "$@"; do
    case "$arg" in
        --existing-proxy) mode=$arg ;;
        --rotate) rotate=true ;;
        *) echo 'Use --existing-proxy or --rotate.' >&2; exit 2 ;;
    esac
done
case "$domain" in
    ''|*[!a-zA-Z0-9.-]*|.*|*..*|*.) printf '%s\n' 'Usage: sh deploy/relay/setup.sh relay.example.com' >&2; exit 2 ;;
    *.*) ;;
    *) printf '%s\n' 'Use a full hostname such as relay.example.com.' >&2; exit 2 ;;
esac
domain=$(printf '%s' "$domain" | tr '[:upper:]' '[:lower:]')
directory=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
env_file="$directory/.env"
if ! docker compose version >/dev/null 2>&1; then
    printf '%s\n' 'Install Docker with the Compose plugin on this server, then run this command again.' >&2
    exit 1
fi
if ! command -v openssl >/dev/null 2>&1; then
    printf '%s\n' 'Install OpenSSL on this server, then run this command again.' >&2
    exit 1
fi

if [ ! -e "$env_file" ]; then
    umask 077
    token=$(openssl rand -hex 32)
    (set -C; printf 'NOTDOT_RELAY_DOMAIN=%s\nNOTDOT_RELAY_TOKEN=%s\n' "$domain" "$token" >"$env_file")
else
    saved_domain=$(sed -n 's/^NOTDOT_RELAY_DOMAIN=//p' "$env_file")
    token=$(sed -n 's/^NOTDOT_RELAY_TOKEN=//p' "$env_file")
    if [ "$saved_domain" != "$domain" ]; then
        printf '%s\n' 'A relay is already set up here for another hostname. Run the command with that hostname.' >&2
        exit 1
    fi
fi
case "$token" in
    *[!a-fA-F0-9]*|'') printf '%s\n' 'The relay setup file is invalid.' >&2; exit 1 ;;
esac
if [ "${#token}" -ne 64 ]; then
    printf '%s\n' 'The relay setup file is invalid.' >&2
    exit 1
fi

if [ "$rotate" = true ]; then
    umask 077
    token=$(openssl rand -hex 32)
    tmp=$(mktemp "$directory/.env.XXXXXX")
    trap 'rm -f "$tmp"' EXIT
    printf 'NOTDOT_RELAY_DOMAIN=%s\nNOTDOT_RELAY_TOKEN=%s\n' "$domain" "$token" > "$tmp"
    mv "$tmp" "$env_file"
fi

set -- docker compose --env-file "$env_file" -f "$directory/self-hosted.compose.yaml"
if [ "$mode" = --existing-proxy ]; then
    "$@" -f "$directory/existing-proxy.compose.yaml" up -d relay
else
    "$@" up -d
fi
if [ ! -t 1 ]; then
    echo 'Relay started. Run setup in an interactive terminal to see your private code.'
    exit 0
fi
printf '\nPaste this private setup code in notdot → Settings → App → Phones.\n'
printf 'notdot-relay:1:https://%s#%s\n' "$domain" "$token"
