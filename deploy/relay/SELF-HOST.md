# Use your own relay

The relay lets your phone reach the computer running notdot when you're away
from home. Your phone and computer still try to connect directly first. The
relay forwards encrypted traffic and can see when devices connect and how much
traffic they send.

## Set up the server

Use a server with Docker Compose, OpenSSL, and a hostname that points to it.
For this setup, ports 80 and 443 need to be free and reachable from the internet
so Caddy can obtain and renew the HTTPS certificate.

From the notdot repository on the server, run:

```sh
sh deploy/relay/setup.sh relay.example.com
```

Use your hostname in place of `relay.example.com`. The command starts the
relay and displays a private setup code in an interactive terminal. Redirected
output omits the code. Keep the server's `deploy/relay/.env` file private.
Running the same
command again shows the same code and keeps existing relay access working.

If you already run an HTTPS reverse proxy on this server, add
`--existing-proxy` to the setup command. Forward the relay hostname to
`http://127.0.0.1:3340` and preserve WebSocket upgrades and the Authorization
header. The relay listens on loopback and your proxy handles HTTPS.

## Connect notdot

1. On your computer, open **Settings → App → Phones**, turn on phone
   connections, and open **Connect away from home with your own relay**.
2. Paste the setup code and click **Save relay**. Use **Refresh phones** to
   check whether the relay has connected. If it stays offline, check your
   server's hostname, ports and certificate.
3. Get your phone and computer on the same Wi-Fi. Show a fresh pairing QR code
   and scan it in notdot on your phone. Compare the numbers and approve the
   request on your computer. The phone receives relay access at approval.
4. Leave notdot running on the computer. Try **Tap to talk** on your phone with
   Wi-Fi off to check that mobile data works.

notdot saves the code in your computer's key store. Older versions stored it
in the phone settings file. The app moves it on startup when the key store
is available. If the key store is locked, unlock it and restart notdot.

Phones already linked before relay setup need to scan a fresh code. Changing
the relay address or code also requires pairing again. If someone gets the
setup code, rerun the setup command with `--rotate` to replace the token
and restart the relay. Use the new
setup code on the computer and pair your phones again.

To stop using the relay, choose **Remove relay** in desktop Settings. To stop
the server, run:

```sh
docker compose --env-file deploy/relay/.env -f deploy/relay/self-hosted.compose.yaml down
```
