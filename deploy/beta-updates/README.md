# Private Windows phone beta updates

For Cloudflare hosting, use the [private R2 and Worker guide](cloudflare/README.md).

For a self-hosted origin, use a dedicated HTTPS hostname and a directory private to the origin server.
Keep the installer and the update manifest behind the same authentication
rule. Testers do not need GitHub credentials.

1. Configure the hostname in DNS and set `NOTDOT_BETA_HOST` for Caddy. Use the
   supplied Caddyfile and a private file named `/etc/caddy/notdot-beta-testers`.
   Each line in that file contains one assigned tester name and its Caddy
   password hash. Generate a different random URL-safe password of at least
   32 characters for each tester. Use Caddy's password hashing command and
   share the un-hashed `name:password` access code privately.
2. Set the repository variable `NOTDOT_BETA_UPDATE_ORIGIN` to
   `https://<your-beta-host>`. The beta workflow uses the existing Tauri
   signing secrets, and uses a separate application identifier, version
   stream and update origin. The stable updater still verifies its existing
   stable release source.
3. Retrieve the encrypted build artifact privately. Publish its
   `windows/beta/releases/<version>/` directory to `/srv/notdot-beta` first.
   Move the supplied `windows/beta/latest.json` into place last, using a
   rename on the same filesystem. With the configured origin, the archive
   includes both the signed installer and the matching update manifest.
4. Send the tester the first installer privately. In **Settings → App →
   Startup & updates**, the tester enters **Beta access code** once on each
   computer. **Check for updates** works on demand. The automatic toggle
   checks periodically, and installing still requires confirmation.
5. Before inviting testers, check that both the manifest and the installer
   return HTTP 401 without credentials. Verify both with an enrolled test
   account and install a second, higher signed beta in an existing beta
   app. Restore the previous manifest if publication needs to be paused.
   To revoke a tester, remove their hashed entry and reload Caddy.

The installer uses Tauri's updater signature. Windows publisher signing is
a separate signing process. Testers on older betas need one final manual
upgrade to gain access to the private channel.
