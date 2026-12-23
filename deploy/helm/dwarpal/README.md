# Dwarpal Helm chart

```sh
helm install gw oci://ghcr.io/rajrr6/charts/dwarpal --version 0.1.0 -f my-values.yaml
# or, from a clone of the repository:
helm install gw deploy/helm/dwarpal -f my-values.yaml
```

Put the gateway's config in `config` (TOML) and list the ports it listens on
in `ports`. See [values.yaml](values.yaml) for every setting.

- The config is mounted at `/etc/dwarpal/gateway.toml`. Changing `config`
  rolls the pods. Changes made in the admin dashboard last until the pod
  restarts.
- The admin dashboard listens on the pod's loopback; reach it with
  `kubectl port-forward deploy/<release>-dwarpal 9901:9901`.
- Secrets such as LLM provider keys or the Redis password go in `env` or
  `envFrom` from a Secret; certificates, JWT keys and plugins in
  `extraVolumes` and `extraVolumeMounts`.
- Pods run as a non-root user with a read-only root filesystem and no
  Linux capabilities.
