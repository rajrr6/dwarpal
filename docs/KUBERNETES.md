# Kubernetes and service discovery

Dwarpal runs in Kubernetes from the Helm chart in
[deploy/helm/dwarpal](../deploy/helm/dwarpal/README.md). Two things tie it
to the cluster, each usable without the other:

- **Service discovery:** an upstream takes its targets from the ready pods
  of a Service (or from Consul, or DNS SRV records) instead of a fixed list.
- **The Gateway API:** dwarpal is the controller of a GatewayClass. The
  HTTPRoutes and GRPCRoutes attached to its Gateways become routes, and
  their status says whether each was taken.

## Service discovery

```toml
[[upstream]]
name = "orders"
targets = []                 # may be empty with discovery
[upstream.discovery]
kind = "kubernetes"
service = "orders"
namespace = "shop"           # default: [kubernetes] namespace, else the pod's own
port = "80"                  # the Service port, by number or name
refresh_secs = 10            # the default
```

- **`kubernetes`** reads the Service's EndpointSlices and keeps the ready
  endpoints, on the target port behind the Service port named. Terminating
  and unready pods are left out, so Kubernetes' readiness probes do the
  health checking; turn the upstream's own checks off
  (`health_check_interval_secs = 0`) or keep them as a second opinion.
  Traffic goes to the pods directly, not through the Service's virtual IP,
  so the gateway's own load balancing, sticky hashing and circuit breaker
  apply per pod.
- **`consul`** asks a Consul agent (`address`, default
  `http://127.0.0.1:8500`) for the instances of `service` that pass their
  health checks, optionally with a `tag` and in a `datacenter`, with the
  ACL token in the environment variable `token_env`. Each instance's
  passing weight becomes its weight.
- **`dns_srv`** looks up SRV records for `service` (such as
  `_http._tcp.orders.example.com`) at the name servers in
  `/etc/resolv.conf`: the records of the lowest priority, by weight. Use
  it for Consul's DNS interface, Kubernetes headless Services
  (`_http._tcp.orders.shop.svc.cluster.local`) or any other registry that
  publishes SRV records.

Targets found this way are added to any listed in `targets`. They are
looked up again every `refresh_secs`; when they change, the upstream gets a
new balancer, checked before it takes traffic, as with a config change. A
lookup that fails, or finds nothing, keeps the last good answer and logs
why, so a registry that is down for a moment never empties an upstream.
When the very first lookup fails, the upstream has only its listed targets
(possibly none, answering 502) until a later one works; the gateway still
starts.

## The Gateway API

```toml
[kubernetes]
gateway_class = "dwarpal"
```

With the Gateway API CRDs installed and a GatewayClass whose
`controllerName` is `dwarpal.dev/gateway-controller` (the Helm chart makes
both settings and the class), every `sync_secs` (default 5) the gateway
reads the class, the Gateways of that class in every namespace, the
HTTPRoutes attached to them and the ReferenceGrants, and makes routes from
them.

```yaml
apiVersion: gateway.networking.k8s.io/v1
kind: Gateway
metadata: { name: edge, namespace: infra }
spec:
  gatewayClassName: dwarpal
  listeners:
    - { name: http, port: 80, protocol: HTTP, allowedRoutes: { namespaces: { from: All } } }
---
apiVersion: gateway.networking.k8s.io/v1
kind: HTTPRoute
metadata: { name: orders, namespace: shop }
spec:
  parentRefs: [{ name: edge, namespace: infra }]
  hostnames: [shop.example.com]
  rules:
    - matches: [{ path: { type: PathPrefix, value: /orders } }]
      backendRefs:
        - { name: orders, port: 80, weight: 90 }
        - { name: orders-next, port: 80, weight: 10 }
```

### What maps to what

| Gateway API | dwarpal |
|---|---|
| route `hostnames`, listener `hostname` | `host`, one route per host where they overlap |
| `PathPrefix` and `Exact` path matches | `path_prefix`, `path_exact` |
| `method` match | `methods` |
| `backendRefs` to a Service port | an upstream with `kubernetes` discovery, one per Service port |
| two `backendRefs` with weights | `canary`: the second gets its share of the requests |
| `RequestHeaderModifier`, `ResponseHeaderModifier` | `request_headers`, `response_headers` (`add` acts as `set`) |
| `RequestRedirect` | `redirect` (scheme, hostname, port, path, status) |
| `URLRewrite` with a path | `strip_prefix` and `rewrite` |
| `RequestMirror` | `mirror` of every request |
| `ReferenceGrant` | needed for a backend in another namespace |
| `allowedRoutes.namespaces.from` `Same` or `All` | which namespaces' routes a listener takes |

Not supported, and said so in the HTTPRoute's status (the rest of the
route is still served): header, query and regular-expression matches,
`URLRewrite` hostnames, more than two weighted backends, filters on a
backendRef, `ExtensionRef` filters, `allowedRoutes` namespace selectors, and
listener protocols other than HTTP and HTTPS. When two routes claim the
same host, path and methods, the older HTTPRoute wins and the newer one's
status names the clash.

### GRPCRoutes

GRPCRoutes are read the same way, on the same HTTP and HTTPS listeners,
with the same hostnames, backends, weights, `ReferenceGrant`s, header
filters and mirrors:

```yaml
apiVersion: gateway.networking.k8s.io/v1
kind: GRPCRoute
metadata: { name: greeter, namespace: shop }
spec:
  parentRefs: [{ name: edge, namespace: default }]
  hostnames: [grpc.example.com]
  rules:
    - matches: [{ method: { service: helloworld.Greeter, method: SayHello } }]
      backendRefs: [{ name: greeter, port: 50051 }]
```

| GRPCRoute | dwarpal |
|---|---|
| `method` with `service` and `method` | `path_prefix = "/service/method"`, `path_exact = true` |
| `method` with `service` only | `path_prefix = "/service/"` |
| no `method` | every path |
| `backendRefs` | an upstream with `http2 = true` (h2c) following the Service |

The Services a GRPCRoute names get upstreams of their own, spoken to over
cleartext HTTP/2, even when an HTTPRoute names the same Service. Clients
reach them over HTTP/2: TLS on `[server.tls]`, or cleartext with
`[server] h2c = true`. Not supported, and said so in the status:
`RegularExpression` method matches, a method without a service, and
header matches.

### How the routes live

Routes and upstreams made from the Gateway API are named `k8s.…` and carry
`kubernetes = "HTTPRoute shop/orders"`. They sit next to the config file's
own routes (one the file already has for the same host, path and methods
wins) but are never
written to the file or shared with a fleet: each gateway makes its own from
its cluster, so several replicas behind one Service all serve the same
routes. The dashboard lists them, marked "From Kubernetes", without Edit or
Delete: change them in the cluster. A file route may not use an upstream
made this way; give it a `kubernetes` discovery upstream of its own.

A read of the cluster that fails keeps the routes the last good one made.
A cluster without the Gateway API CRDs serves none. Taking
`gateway_class` out removes them.

### Listeners, ports and TLS

Listeners don't open ports. The gateway serves every listener on its own
`server.listen` (and `[server.tls]`), behind the Kubernetes Service in
front of it; point a LoadBalancer Service (`service.type` in the chart) or
your ingress load balancer at it. Listener `certificateRefs` are not read:
certificates come from dwarpal's own config or its ACME support.

### Status

Unless `write_status = false`, the gateway writes `status` back: the
GatewayClass's `Accepted`, each Gateway's `Accepted` and `Programmed` with
each listener's attached route count, and on each HTTPRoute and GRPCRoute one entry per
Gateway of ours with `Accepted` and `ResolvedRefs`. It writes only when
something changed, and leaves other controllers' entries as they are.

```sh
kubectl -n shop get httproute orders -o jsonpath='{.status.parents[0].conditions}'
```

### Access it needs

The chart's ClusterRole: `get` and `list` on Services and EndpointSlices
(for discovery), on GatewayClasses, Gateways, HTTPRoutes, GRPCRoutes and
ReferenceGrants, and `patch` on their `status`. Outside a pod, set
`[kubernetes] api_url`, `token_file` and `ca_file`.
