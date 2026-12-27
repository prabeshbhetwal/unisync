# UniSync relay on Cloudflare Workers

## Deploy

```bash
cd crates/unisync-relay/cloudflare
wrangler secret put RELAY_TOKEN   # required
wrangler deploy                   # Wrangler 4.36 or later
```

Give the same token to every device that uses the relay.

**Updating an existing Worker:** set `RELAY_TOKEN` (or `ALLOW_OPEN_RELAY`) before
you deploy. A Worker with neither answers every request with HTTP 503.

## Settings

| Name | Purpose |
|---|---|
| `RELAY_TOKEN` | Secret. Clients must send it as a bearer token. |
| `ALLOW_OPEN_RELAY` | `"true"` accepts requests without a token. Anyone who finds the Worker can then use it and your quota. |
| `ALLOWED_ORIGINS` | Comma-separated web origins for the Web Companion. Unset allows only pages served from the same computer. |
| `RATE_LIMITER` | Requests per client address, configured in `wrangler.toml`. |

## Limits

- A mailbox holds 128 items. The oldest is removed for a new one, and the sender is told.
- A mailbox holds 32 MiB. Past that, uploads are refused with HTTP 507 until items expire.
- Items expire after their TTL (at most 7 days), counted from when the relay receives them.
