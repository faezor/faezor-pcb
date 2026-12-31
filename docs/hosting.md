# Run it on a server

faezor-pcb has **no sign-in**: whoever reaches it can see, change and delete every project, and run
commands in its container through the MCP endpoint. On your own machine the port is only open to that machine
(127.0.0.1). On a server, put it behind a reverse proxy that signs people in, and never publish its port directly.

## The pieces

```yaml
# compose.yaml on the server
services:
  faezor:
    build: .                           # in a checkout of this repository
    image: faezor-pcb:local
    restart: unless-stopped
    ports:
      - "127.0.0.1:8470:8470"          # only the proxy on this host reaches it
    environment:
      PUBLIC_URL: https://faezor.example.com
      ALLOWED_HOSTS: faezor.example.com
    volumes:
      - ./boards:/opt/pcbw/boards
      - faezor-data:/data
volumes:
  faezor-data:
```

The server answers only requests whose `Host` is its own (`PUBLIC_URL`, `ALLOWED_HOSTS`) and refuses browser requests
from other origins, so the proxy must pass the original `Host` header.

## A proxy with sign-in

Any proxy that authenticates before it forwards works: Caddy or nginx with basic auth or client certificates, an SSO
forward-auth (authentik, Authelia, oauth2-proxy), or a private network (Tailscale, WireGuard) instead of the public
internet. Caddy with basic auth:

```
faezor.example.com {
    basic_auth {
        you <bcrypt hash from `caddy hash-password`>
    }
    reverse_proxy 127.0.0.1:8470 {
        transport http {
            read_timeout 15m       # long MCP calls (job_status waits up to 5 minutes)
        }
    }
}
```

Your agent then needs the same credentials: most MCP clients take headers, e.g. Claude Code
`claude mcp add --transport http faezor https://faezor.example.com/mcp --header "Authorization: Basic <base64 of you:password>"`.

## Resources

Routing and the gate are CPU-heavy: 4 cores and 8 GB are enough for small boards, dense 4-6 layer boards route faster
with more cores (pcbr uses all of them). One heavy job runs at a time.

## Backups and updates

As on a desktop ([install.md](install.md)): `./boards` plus the volume `faezor-data`; `git pull && docker compose up
-d --build` to update.
