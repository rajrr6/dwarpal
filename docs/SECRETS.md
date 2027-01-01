# Secrets from Vault and cloud key services

Every Dwarpal setting that needs a secret names an environment variable
(`key_env`, `password_env`, `secret_env`, `token_env`, ...) or a file
(`sign_secret_file`, `hmac_secret_file`, `client_secret_file`,
`api_token_file`, a log sink's `header_files`). With a `[secrets]` section, those values can come from
HashiCorp Vault (or OpenBao), AWS Secrets Manager, AWS KMS, Google Secret
Manager, Google Cloud KMS or Azure Key Vault instead, and are fetched again
as they rotate.

```toml
[secrets]
refresh_secs = 300                 # 0: only at start and on reload

[secrets.vault]
address = "https://vault.internal:8200"
auth = "kubernetes"                # token (default) | approle | kubernetes
role = "dwarpal"

[secrets.env]
OPENAI_KEY     = "vault:secret/data/dwarpal#openai"
SMTP_PASSWORD  = "aws-sm:prod/smtp#password"
CLUSTER_SECRET = "aws-kms:AQICAHh...=="
REDIS_PASSWORD = "gcp-sm:projects/acme/secrets/redis"
JWT_HMAC       = "azure-kv:acme-vault/jwt-hmac"
UPSTREAM_SIGN  = "file:/run/secrets/sign"

[[llm.route.provider]]
upstream = "openai"
key_env = "OPENAI_KEY"             # unchanged: now read from Vault

[[jwt_issuer]]
name = "internal"
issuer = "https://auth.internal"
hmac_secret_file = "secret:JWT_HMAC"   # a file setting reads an entry
```

A name listed in `[secrets.env]` always comes from there, even if the
environment has it too. Any other name comes from the environment as
before, so a config without `[secrets]` works as it always did.

## Sources

| Reference | Reads |
|---|---|
| `vault:<path>#<field>` | A Vault path under `/v1/`. KV version 2 paths have `/data/` after the mount (`secret/data/app`); version 1 paths don't. `#field` may be left out when the secret has one field |
| `aws-sm:<name or ARN>[#field]` | AWS Secrets Manager, the current version. `#field` picks one key of a JSON secret |
| `aws-kms:<base64>` | A ciphertext from `aws kms encrypt`, decrypted with KMS. The ciphertext can sit in the config or in Git; only a machine allowed to decrypt can read it |
| `gcp-sm:projects/<p>/secrets/<s>[/versions/<v>][#field]` | Google Secret Manager, `latest` unless a version is given |
| `gcp-kms:projects/<p>/locations/<l>/keyRings/<r>/cryptoKeys/<k>:<base64>` | A ciphertext decrypted with Cloud KMS |
| `azure-kv:<vault>/<secret>[/<version>][#field]` | Azure Key Vault, the current version unless one is given |
| `env:<NAME>` | Another environment variable |
| `file:/path` | A file, such as a mounted Kubernetes or Docker secret |

A trailing newline is dropped from every value; an empty value is an error.

## Signing in

Each gateway signs in with its own identity, so `[secrets]` is never shared
with the fleet (like `[server]` and `[cluster]`, it belongs to the machine).

| Store | How | Settings |
|---|---|---|
| Vault | `token`: a token from `VAULT_TOKEN` (or `token_env`). `approle`: `VAULT_ROLE_ID` and `VAULT_SECRET_ID` (or `role_id_env`, `secret_id_env`). `kubernetes`: the pod's service account token and `role` | `address` (or `VAULT_ADDR`), `namespace` (or `VAULT_NAMESPACE`), `ca_file`, `mount`, `jwt_file`. Tokens made by signing in are revoked after each round of fetches |
| AWS | In order: `AWS_ACCESS_KEY_ID` + `AWS_SECRET_ACCESS_KEY` (+ `AWS_SESSION_TOKEN`); web identity (`AWS_WEB_IDENTITY_TOKEN_FILE` + `AWS_ROLE_ARN`, as EKS IRSA sets); the ECS or EKS Pod Identity agent; the EC2 instance role (IMDSv2) | `region` (or `AWS_REGION`), `endpoint` for a VPC endpoint or LocalStack |
| Google Cloud | `credentials_file` or `GOOGLE_APPLICATION_CREDENTIALS` (a service account key, or `gcloud auth application-default login`'s file); else the metadata server (GKE Workload Identity, Cloud Run, Compute Engine) | `endpoint` |
| Azure | `tenant_id` + `client_id` + `client_secret_env` (an app); else `AZURE_FEDERATED_TOKEN_FILE` (AKS workload identity); else the managed identity (App Service, VMs) | `endpoint` for a private endpoint or another Azure cloud |

The IAM permissions needed are read-only: `secretsmanager:GetSecretValue`,
`kms:Decrypt`; `roles/secretmanager.secretAccessor`,
`roles/cloudkms.cryptoKeyDecrypter`; Key Vault *Secrets User*; a Vault
policy with `read` on the paths.

## When values are fetched

- **At start**, before anything reads a secret. If any entry can't be
  fetched, the gateway doesn't start, and says which entry and why (never a
  value). So it never runs with a missing key.
- **On reload** (`POST /api/reload` or the dashboard) when `[secrets]`
  changed. A secret that can't be fetched refuses the reload; the running
  config and its secrets stay.
- **Every `refresh_secs`** (default 300). A failed fetch keeps the last good
  value and shows the error on the dashboard. When a value changed, the
  live config is built again, so LLM provider keys, upstream signing
  secrets and JWT HMAC secrets switch at once, and a `secrets_rotated` line
  naming the variables goes to stdout. Alert emails, single sign-on and
  ACME DNS tokens read theirs on each use. The fleet secret and the
  rate-limit store's Redis password are read at start: restart to change
  them.
- **Now**, from the Settings tab's *Fetch secrets now* or
  `POST /api/secrets/refresh` (Owner).

## Checking

```sh
dwarpal secrets check --config gateway.toml
ok    OPENAI_KEY               vault:secret/data/dwarpal#openai (version 7)
FAIL  SMTP_PASSWORD            aws-sm:prod/smtp#password: AWS Secrets Manager answered 400: Secrets Manager can't find the specified secret.
```

It exits 0 when every entry was fetched, so it fits a deploy pipeline or an
init container. `GET /api/secrets` and the dashboard's Settings tab show
each entry's source, version, when it was fetched and last changed, and the
last error.

## What is kept where

Values live only in the gateway's memory. They are never written to the
config file, the fleet's store, logs, the history, the admin API or the
dashboard. The references in `[secrets.env]` are not secret: a KMS
ciphertext is safe to commit, and a Vault path only names where to look.
Calls to stores go over HTTPS; `http://` is refused except to this machine
(and the link-local metadata services clouds use for sign-in).
