#!/usr/bin/env bash
# Copyright 2026 The Dwarpal Authors
# SPDX-License-Identifier: Apache-2.0
#
# The Gateway API and Kubernetes service discovery, end to end, on a kind
# cluster that already has the ghcr.io/rajrr6/dwarpal:ci image loaded:
# installs the Gateway API CRDs and the chart with the Gateway API on,
# runs two backends, and checks that an HTTPRoute reaches them, that its
# status says Accepted, that a GRPCRoute is taken and routed by service,
# that a scaled backend's new pods take traffic, and
# that deleting the route takes it away again.
set -euo pipefail

GATEWAY_API=${GATEWAY_API:-v1.2.1}
kubectl apply -f "https://github.com/kubernetes-sigs/gateway-api/releases/download/${GATEWAY_API}/standard-install.yaml"
kubectl wait --for=condition=Established crd/httproutes.gateway.networking.k8s.io --timeout=60s

kubectl create namespace shop
for app in orders orders-next; do
  kubectl -n shop create deployment "$app" --image=registry.k8s.io/e2e-test-images/agnhost:2.39 \
    --replicas=1 -- /agnhost netexec --http-port=8080
  kubectl -n shop expose deployment "$app" --port=80 --target-port=8080 --name="$app"
done
kubectl -n shop rollout status deployment/orders --timeout=120s
kubectl -n shop rollout status deployment/orders-next --timeout=120s

cat > /tmp/values.yaml <<'VALUES'
kubernetes:
  enabled: true
  gatewayClass: dwarpal
config: |
  [server]
  listen = "0.0.0.0:8080"

  # Service discovery without the Gateway API: an upstream that follows
  # the Service's ready pods.
  [[upstream]]
  name = "orders-direct"
  targets = []
  health_check_interval_secs = 0
  [upstream.discovery]
  kind = "kubernetes"
  service = "orders"
  namespace = "shop"
  port = "80"
  refresh_secs = 2

  [[route]]
  name = "direct"
  path_prefix = "/direct"
  strip_prefix = true
  upstream = "orders-direct"
VALUES
helm install gw deploy/helm/dwarpal --wait --timeout 3m \
  --set image.tag=ci --set image.pullPolicy=Never --set replicaCount=1 -f /tmp/values.yaml

kubectl get gatewayclass dwarpal -o yaml

kubectl apply -f - <<'YAML'
apiVersion: gateway.networking.k8s.io/v1
kind: Gateway
metadata: { name: edge, namespace: default }
spec:
  gatewayClassName: dwarpal
  listeners:
    - name: http
      port: 80
      protocol: HTTP
      allowedRoutes: { namespaces: { from: All } }
---
apiVersion: gateway.networking.k8s.io/v1
kind: HTTPRoute
metadata: { name: orders, namespace: shop }
spec:
  parentRefs: [{ name: edge, namespace: default }]
  hostnames: [shop.example.com]
  rules:
    - matches: [{ path: { type: PathPrefix, value: /api } }]
      filters:
        - type: URLRewrite
          urlRewrite: { path: { type: ReplacePrefixMatch, replacePrefixMatch: / } }
        - type: ResponseHeaderModifier
          responseHeaderModifier: { set: [{ name: x-served-by, value: dwarpal }] }
      backendRefs: [{ name: orders, port: 80 }]
    - matches: [{ path: { type: Exact, value: /next/hostname } }]
      filters:
        - type: URLRewrite
          urlRewrite: { path: { type: ReplaceFullPath, replaceFullPath: /hostname } }
      backendRefs: [{ name: orders-next, port: 80 }]
YAML

kubectl port-forward svc/gw-dwarpal 18080:8080 >/dev/null 2>&1 &
PF=$!
trap 'kill $PF 2>/dev/null || true' EXIT
for i in $(seq 30); do curl -sf http://127.0.0.1:18080/__dwarpal/health >/dev/null && break; sleep 1; done

get() { curl -s -H "host: shop.example.com" "http://127.0.0.1:18080$1"; }
code() { curl -s -o /dev/null -w '%{http_code}' -H "host: ${2:-shop.example.com}" "http://127.0.0.1:18080$1"; }

echo "--- the route reaches the backend"
for i in $(seq 60); do [ "$(code /api/hostname)" = 200 ] && break; sleep 1; done
test "$(code /api/hostname)" = 200
get /api/hostname | grep -q '^orders-'
curl -s -D - -o /dev/null -H "host: shop.example.com" http://127.0.0.1:18080/api/hostname | grep -qi '^x-served-by: dwarpal'
get /next/hostname | grep -q '^orders-next-'
test "$(code /next/hostname/x)" = 404   # exact match only
test "$(code /api/hostname other.example.com)" = 404   # hostname is matched

echo "--- status says Accepted"
for i in $(seq 30); do
  s=$(kubectl -n shop get httproute orders -o jsonpath='{.status.parents[0].conditions[?(@.type=="Accepted")].status}')
  [ "$s" = True ] && break; sleep 1
done
test "$s" = True
kubectl get gateway edge -o jsonpath='{.status.listeners[0].attachedRoutes}' | grep -qx 1
kubectl get gatewayclass dwarpal -o jsonpath='{.status.conditions[?(@.type=="Accepted")].status}' | grep -qx True

echo "--- a GRPCRoute is taken"
kubectl apply -f - <<'YAML'
apiVersion: gateway.networking.k8s.io/v1
kind: GRPCRoute
metadata: { name: greeter, namespace: shop }
spec:
  parentRefs: [{ name: edge, namespace: default }]
  hostnames: [grpc.example.com]
  rules:
    - matches: [{ method: { service: helloworld.Greeter } }]
      backendRefs: [{ name: orders, port: 80 }]
YAML
for i in $(seq 30); do
  s=$(kubectl -n shop get grpcroute greeter -o jsonpath='{.status.parents[0].conditions[?(@.type=="Accepted")].status}')
  [ "$s" = True ] && break; sleep 1
done
test "$s" = True
# Routed by service (to a backend that doesn't speak HTTP/2, so not a 404).
for i in $(seq 30); do [ "$(code /helloworld.Greeter/SayHello grpc.example.com)" != 404 ] && break; sleep 1; done
test "$(code /helloworld.Greeter/SayHello grpc.example.com)" != 404
test "$(code /other.Service/Call grpc.example.com)" = 404
kubectl -n shop delete grpcroute greeter

echo "--- discovery without the Gateway API"
for i in $(seq 30); do [ "$(code /direct/hostname any.host)" = 200 ] && break; sleep 1; done
curl -s http://127.0.0.1:18080/direct/hostname | grep -q '^orders-'

echo "--- a scaled backend's new pods take traffic"
kubectl -n shop scale deployment/orders --replicas=3
kubectl -n shop rollout status deployment/orders --timeout=120s
seen=""
for i in $(seq 90); do
  seen=$(for j in $(seq 30); do get /api/hostname; echo; done | sort -u | grep -c '^orders-' || true)
  [ "$seen" -ge 3 ] && break; sleep 1
done
test "$seen" -ge 3

echo "--- deleting the route takes it away"
kubectl -n shop delete httproute orders
for i in $(seq 30); do [ "$(code /api/hostname)" = 404 ] && break; sleep 1; done
test "$(code /api/hostname)" = 404
echo "Gateway API checks passed"
