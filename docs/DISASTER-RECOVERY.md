# Running a fleet, and disaster recovery

This guide covers running many Dwarpal gateways from one config, seeing them
all in one dashboard, and keeping a standby site that can take over when the
primary site is lost. `tests/cluster/drill.sh` runs every step below against
real Redis servers and gateways; CI runs it on every change.

## How it fits together

```
        site main (primary)                     site dr (standby)
  ┌──────────────────────────────┐       ┌──────────────────────────────┐
  │ gateway  gateway  gateway    │       │ gateway  gateway             │
  │    └────────┼────────┘       │ copy  │    └────────┘                │
  │          Redis  ◄────────────┼───────┼──── Redis                    │
  │   config v42, epoch 3        │       │   config v42, epoch 3        │
  └──────────────────────────────┘       └──────────────────────────────┘
```

- Each **site** (a data centre or region) has one Redis or Valkey server,
  its **store**. It holds the site's config, signed with the fleet's secret,
  and a heartbeat from each gateway.
- A change made on any gateway of the primary site (dashboard, admin API,
  developer portal, or a reload of a hand-edited file) is checked and built
  there, written to the store, then made live. The site's other gateways
  pick it up within `sync_secs` (default 2) and save it to their own file.
- Each gateway of the **standby** site reads the primary's store too,
  copies every new config into its own store and runs it. It serves traffic
  as normal, but refuses config changes (409 `standby_read_only`).
- Things that belong to one machine are never shared: `[server]`,
  `[metrics]`, `[tracing]`, `[rate_limit_store]`, `[cluster]`, and the
  `listen`, `tls` and `allow_remote` settings of `[admin]` and `[portal]`.
- Files a config names (plugins, signing secrets, JWT keys, client CAs,
  certificates) are not copied: ship the same files at the same paths to
  every gateway, as part of the image or a shared volume.
- Idempotency keys are shared by the gateways of a site through its store,
  so a retried payment that lands on another gateway still gets the first
  answer. A caller's quota of live keys (`max_keys_per_caller`) counts
  across all of them too: the store checks the count and claims the key in
  one Lua script. Rate limits are shared with `[rate_limit_store]`, which can point
  at the same Redis.
- The response cache is shared by the gateways of a site: an answer one
  gateway keeps is copied to the others through the store (signed with the
  fleet secret, bodies up to 1 MiB), and a purge on one empties them all.
  `[cache] fleet = false` keeps each gateway's cache to itself.
- Reliability targets count the whole site's traffic: each gateway adds
  its counts to the store every 30 seconds and reads back everyone's, and
  only the first gateway to see a warning emails it.
- None of this is on a request's path: a request never waits for the
  store, and when it is down every gateway goes on alone (its own keys,
  cache and counts) and catches up when it is back.

## Set up

1. Make a fleet secret, 32 bytes or more, and give the same value to every
   gateway of both sites, for example from your secret manager:

   ```sh
   dwarpal new-key        # use the "key:" line
   export DWARPAL_FLEET_SECRET=...
   ```

   A config in a store whose signature doesn't match is never applied, so
   write access to Redis alone can't change your gateways. Keep Redis on a
   private network all the same: it holds key hashes and your routes.

2. Give each gateway a `[cluster]` section. Primary site:

   ```toml
   [cluster]
   site = "main"
   store = "10.0.1.5:6379"         # this site's Redis
   peer_store = "10.8.1.5:6379"    # the standby site's Redis
   secret_env = "DWARPAL_FLEET_SECRET"
   admin_url = "https://gw1.main.internal:9901/"   # linked from the fleet view
   ```

   Standby site:

   ```toml
   [cluster]
   site = "dr"
   store = "10.8.1.5:6379"
   peer_store = "10.0.1.5:6379"
   role = "standby"
   secret_env = "DWARPAL_FLEET_SECRET"
   ```

   `node` defaults to the host name. `role` only matters the first time a
   site's store is empty; after that the store remembers each site's role.

3. Start the primary site's gateways. The first to find the store empty
   puts its config there; every other gateway, new or restarted, starts
   with the store's config. Then start the standby site.

4. Open **Gateways** in any gateway's dashboard. It lists every gateway of
   both sites with the config version it runs, whether it is in sync, and
   its requests and 5xx per second.

Run Redis with `maxmemory-policy noeviction`, so a key is never dropped
before its TTL (a dropped idempotency key could let a retried payment
through twice); when it is full, writes fail and each gateway falls back to
its own keys. Leave room for cached answers the gateways copy to each
other: about one gateway's `[cache] max_bytes` is plenty, since each answer
is kept once and expires with it (or set `[cache] fleet = false`). Turn on Redis persistence (`appendonly yes`) so a restarted store keeps its
config and its role. If a store loses its data anyway, the next gateway of
a primary site fills it again from its own config, and a standby copies
the primary's again.

## Traffic

Dwarpal keeps config in step; sending users to the right site is up to your
DNS or global load balancer. Both sites serve traffic all the time, so you
can run active-active (each site takes its own users) or active-passive
(DNS points at main, with a health-checked failover record to dr). The
standby only refuses config changes.

## When the primary site is lost

1. Check that it really is gone, and not just cut off from you:

   ```sh
   dwarpal cluster status --config /etc/dwarpal/gateway.toml
   ```

   This shows both stores: their role, epoch, config version and who wrote
   it last, and each gateway's last heartbeat.

2. Promote the standby, from its dashboard (Gateways tab, type the site's
   name, Promote; Owner role only), or on any of its machines:

   ```sh
   dwarpal cluster promote --config /etc/dwarpal/gateway.toml --site dr
   ```

   The standby becomes primary with a new epoch, one past both sites'. Its
   gateways take changes from their next sync on. It runs the last config
   it copied: at most one sync (2 seconds by default) of changes made just
   before the loss can be missing.

3. Point traffic at the standby site, if your DNS failover hasn't already.

The old primary is fenced by the epoch. If it comes back, or was only cut
off, its gateways read the new primary's store, see the higher epoch, mark
their own site standby and follow it. A change made on them in the
meantime is refused as soon as they have stepped down, and the change made
on the new primary wins.

## Planned switch-over and switching back

The same promote, run while both sites are up, is a clean switch-over:
the standby first takes the newest config from the primary, then becomes
primary, then marks the old primary standby at once. Use it to rehearse,
or for maintenance of the primary site.

After an outage, once the old primary has stepped down and caught up (the
fleet view shows its gateways in sync, as standby), promote it again from
its own dashboard or with `dwarpal cluster promote --site main`.

## Upstream names

Targets given as host names are looked up again every `dns_refresh_secs`
(default 30) on each upstream, so a backend that moves to a new address,
such as a database failover behind a DNS name, is followed without a
config change. A changed answer gives that upstream a new balancer,
checked before it takes traffic, and logs an `upstream_dns` line with the
old and new addresses. A failed lookup keeps the addresses it had. `0`
looks names up only when the upstream is created or changed.

## Limits today

- Dashboard sign-in sessions live in the gateway that issued them: open
  one gateway's dashboard (any one), not a round-robin address over all.
- A change waits for the site's store: when it can't be reached, changes
  are refused (503 `cluster_store_unreachable`) rather than made on one
  gateway alone. Traffic is not affected.
- Alerts, attack detection and blocked addresses are still per gateway.
