# Private beta downloads on Cloudflare

Use the Standard storage class and a Worker on the Free plan for a small test group. Cloudflare applies the included storage and request amounts to the account.

1. Create the `notdot-private-beta-updates` R2 bucket. Keep both its public development URL and bucket custom domains off.
2. Deploy the Worker in this directory with Wrangler. It authorises every request before reading R2 and fails closed with an empty tester list. Use its Workers hostname, or attach a dedicated subdomain to the Worker.
3. For each tester generate a separate random URL-safe password with at least 32 characters. The access code is their assigned `name:password`. Store a JSON object in the Worker secret `NOTDOT_BETA_TESTERS`. The keys are names, and each value is the lowercase hexadecimal SHA-256 digest of the complete code. Replace the secret to revoke a tester. Share each code privately.
4. Configure `NOTDOT_BETA_UPDATE_ORIGIN` in the repository to match the Worker’s HTTPS origin before building the beta. Upload the signed installer from the encrypted CI artifact to R2 using its exact `windows/beta/releases/...` key. Put `windows/beta/latest.json` last. Only these two paths are served by the Worker. The installer consumes the signature from the manifest.
5. Check that unauthenticated downloads return HTTP 401 and a tester code gives access to both files. Verify an upgrade from an installed beta using the signed package before inviting testers. Keep the current and previous installers available.
