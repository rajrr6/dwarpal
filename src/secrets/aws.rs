// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! AWS Secrets Manager and KMS, signed with Signature Version 4. The
//! credentials come from the usual chain: environment, web identity
//! (EKS IRSA), the container agent (ECS, EKS Pod Identity), then the EC2
//! instance's role through IMDSv2.

use super::{CALL_TIMEOUT, Env, Fetched, b64, enc, pick_field, store_error, utf8};
use crate::dns::{AwsCredentials, SigningInput, amz_date, sign_v4, xml_tags};
use crate::http_client::{Url, request};
use serde_json::{Value, json};
use std::time::Duration;

/// The machine-local credential endpoints answer at once or not at all.
const LOCAL_TIMEOUT: Duration = Duration::from_secs(2);
const ECS_HOST: &str = "http://169.254.170.2";
const IMDS: &str = "http://169.254.169.254";

pub(crate) struct Client {
    region: String,
    /// Replaces every service's regional URL.
    endpoint: Option<String>,
    creds: AwsCredentials,
}

impl Client {
    pub(crate) fn new(cfg: Option<&super::AwsConfig>, env: Env) -> Result<Client, String> {
        Client::with_local(cfg, env, ECS_HOST, IMDS)
    }

    fn with_local(
        cfg: Option<&super::AwsConfig>,
        env: Env,
        ecs: &str,
        imds: &str,
    ) -> Result<Client, String> {
        let def = super::AwsConfig::default();
        let cfg = cfg.unwrap_or(&def);
        let region = [
            Some(cfg.region.clone()),
            env("AWS_REGION"),
            env("AWS_DEFAULT_REGION"),
        ]
        .into_iter()
        .flatten()
        .map(|r| r.trim().to_string())
        .find(|r| !r.is_empty())
        .ok_or("AWS: set secrets.aws.region or AWS_REGION")?;
        if !region
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(format!("AWS: '{region}' is not a region"));
        }
        let endpoint =
            (!cfg.endpoint.is_empty()).then(|| cfg.endpoint.trim_end_matches('/').to_string());
        let sts = endpoint
            .clone()
            .unwrap_or_else(|| format!("https://sts.{region}.amazonaws.com"));
        let creds = credentials(env, &sts, ecs, imds)?;
        Ok(Client {
            region,
            endpoint,
            creds,
        })
    }

    /// One call to a JSON API (`x-amz-json-1.1`), such as KMS's Decrypt.
    fn call(&self, service: &str, target: &str, body: &Value) -> Result<Value, String> {
        let base = self
            .endpoint
            .clone()
            .unwrap_or_else(|| format!("https://{service}.{}.amazonaws.com", self.region));
        let url = Url::parse(&format!("{base}/"))?;
        let body = body.to_string();
        let ctype = "application/x-amz-json-1.1";
        let signed = sign_v4(
            &self.creds,
            &SigningInput {
                method: "POST",
                host: &url.authority,
                path: "/",
                query: "",
                body: body.as_bytes(),
                region: &self.region,
                service,
                amz_date: &amz_date(std::time::SystemTime::now()),
                headers: &[("content-type", ctype), ("x-amz-target", target)],
            },
        );
        let mut headers: Vec<(&str, &str)> = signed.iter().map(|(k, v)| (*k, v.as_str())).collect();
        headers.push(("content-type", ctype));
        headers.push(("x-amz-target", target));
        let what = if service == "kms" {
            "AWS KMS"
        } else {
            "AWS Secrets Manager"
        };
        let r = request("POST", &url, &headers, body.as_bytes(), CALL_TIMEOUT)
            .map_err(|e| format!("cannot reach {what}: {e}"))?;
        if !(200..300).contains(&r.status) {
            return Err(store_error(what, r.status, &r.body));
        }
        serde_json::from_slice(&r.body).map_err(|_| format!("{what}'s answer is not JSON"))
    }

    pub(crate) fn secret(&self, id: &str, field: Option<&str>) -> Result<Fetched, String> {
        let v = self.call(
            "secretsmanager",
            "secretsmanager.GetSecretValue",
            &json!({ "SecretId": id }),
        )?;
        let text = match (v["SecretString"].as_str(), v["SecretBinary"].as_str()) {
            (Some(s), _) => s.to_string(),
            (None, Some(b)) => utf8(b64(b)?)?,
            _ => return Err("the secret has no value".into()),
        };
        Ok(Fetched {
            value: pick_field(&text, field)?,
            version: v["VersionId"].as_str().map(str::to_string),
        })
    }

    pub(crate) fn decrypt(&self, ciphertext: &str) -> Result<Fetched, String> {
        let v = self.call(
            "kms",
            "TrentService.Decrypt",
            &json!({ "CiphertextBlob": ciphertext }),
        )?;
        let plain = v["Plaintext"]
            .as_str()
            .ok_or("AWS KMS's answer has no Plaintext")?;
        Ok(Fetched {
            value: utf8(b64(plain)?)?,
            // The key it was encrypted with; a new ciphertext shows here.
            version: v["KeyId"].as_str().map(str::to_string),
        })
    }
}

fn nonempty(env: Env, k: &str) -> Option<String> {
    env(k)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// The first credentials found, in the AWS SDKs' order.
fn credentials(env: Env, sts: &str, ecs: &str, imds: &str) -> Result<AwsCredentials, String> {
    if let (Some(key_id), Some(secret)) = (
        nonempty(env, "AWS_ACCESS_KEY_ID"),
        nonempty(env, "AWS_SECRET_ACCESS_KEY"),
    ) {
        return Ok(AwsCredentials {
            key_id,
            secret,
            session_token: nonempty(env, "AWS_SESSION_TOKEN"),
        });
    }
    if let (Some(file), Some(role)) = (
        nonempty(env, "AWS_WEB_IDENTITY_TOKEN_FILE"),
        nonempty(env, "AWS_ROLE_ARN"),
    ) {
        return web_identity(sts, &file, &role, env);
    }
    if let Some(rel) = nonempty(env, "AWS_CONTAINER_CREDENTIALS_RELATIVE_URI") {
        return container(&format!("{ecs}{rel}"), None);
    }
    if let Some(full) = nonempty(env, "AWS_CONTAINER_CREDENTIALS_FULL_URI") {
        let token = match nonempty(env, "AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE") {
            Some(f) => Some(
                std::fs::read_to_string(&f)
                    .map_err(|e| format!("AWS: cannot read {f}: {e}"))?
                    .trim()
                    .to_string(),
            ),
            None => nonempty(env, "AWS_CONTAINER_AUTHORIZATION_TOKEN"),
        };
        return container(&full, token.as_deref());
    }
    instance(imds).map_err(|e| {
        format!(
            "AWS: no credentials: set AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY, or run with an IAM role ({e})"
        )
    })
}

/// STS AssumeRoleWithWebIdentity, which needs no signature.
fn web_identity(sts: &str, file: &str, role: &str, env: Env) -> Result<AwsCredentials, String> {
    let token =
        std::fs::read_to_string(file).map_err(|e| format!("AWS: cannot read {file}: {e}"))?;
    let session = nonempty(env, "AWS_ROLE_SESSION_NAME").unwrap_or_else(|| "dwarpal".into());
    let body = format!(
        "Action=AssumeRoleWithWebIdentity&Version=2011-06-15&RoleArn={}&RoleSessionName={}&WebIdentityToken={}",
        enc(role),
        enc(&session),
        enc(token.trim())
    );
    let url = Url::parse(&format!("{sts}/"))?;
    let r = request(
        "POST",
        &url,
        &[("content-type", "application/x-www-form-urlencoded")],
        body.as_bytes(),
        CALL_TIMEOUT,
    )
    .map_err(|e| format!("cannot reach AWS STS: {e}"))?;
    let text = String::from_utf8_lossy(&r.body).to_string();
    if r.status != 200 {
        let why = xml_tags(&text, "Message")
            .into_iter()
            .next()
            .unwrap_or_else(|| format!("status {}", r.status));
        return Err(format!("AWS STS refused the web identity token: {why}"));
    }
    let tag = |t: &str| xml_tags(&text, t).into_iter().next();
    match (
        tag("AccessKeyId"),
        tag("SecretAccessKey"),
        tag("SessionToken"),
    ) {
        (Some(key_id), Some(secret), Some(t)) => Ok(AwsCredentials {
            key_id,
            secret,
            session_token: Some(t),
        }),
        _ => Err("AWS STS's answer holds no credentials".into()),
    }
}

fn from_json(v: &Value, token_key: &str) -> Result<AwsCredentials, String> {
    match (
        v["AccessKeyId"].as_str(),
        v["SecretAccessKey"].as_str(),
        v[token_key].as_str(),
    ) {
        (Some(k), Some(s), t) => Ok(AwsCredentials {
            key_id: k.to_string(),
            secret: s.to_string(),
            session_token: t.map(str::to_string),
        }),
        _ => Err("the credentials answer holds no keys".into()),
    }
}

/// The ECS or EKS Pod Identity agent.
fn container(url: &str, token: Option<&str>) -> Result<AwsCredentials, String> {
    let u = Url::parse(url)?;
    let headers: Vec<(&str, &str)> = token.map(|t| ("authorization", t)).into_iter().collect();
    let r = request("GET", &u, &headers, b"", LOCAL_TIMEOUT)
        .map_err(|e| format!("cannot reach the container credentials agent: {e}"))?;
    if r.status != 200 {
        return Err(format!(
            "the container credentials agent answered {}",
            r.status
        ));
    }
    let v: Value =
        serde_json::from_slice(&r.body).map_err(|_| "the credentials answer is not JSON")?;
    from_json(&v, "Token")
}

/// The EC2 instance's role, through IMDSv2.
fn instance(imds: &str) -> Result<AwsCredentials, String> {
    let token_url = Url::parse(&format!("{imds}/latest/api/token"))?;
    let t = request(
        "PUT",
        &token_url,
        &[("x-aws-ec2-metadata-token-ttl-seconds", "300")],
        b"",
        LOCAL_TIMEOUT,
    )
    .map_err(|e| format!("no instance metadata: {e}"))?;
    if t.status != 200 {
        return Err(format!("instance metadata answered {}", t.status));
    }
    let token = String::from_utf8_lossy(&t.body).trim().to_string();
    let get = |path: &str| -> Result<String, String> {
        let u = Url::parse(&format!(
            "{imds}/latest/meta-data/iam/security-credentials/{path}"
        ))?;
        let r = request(
            "GET",
            &u,
            &[("x-aws-ec2-metadata-token", &token)],
            b"",
            LOCAL_TIMEOUT,
        )
        .map_err(|e| format!("instance metadata: {e}"))?;
        if r.status != 200 {
            return Err(format!(
                "the instance has no IAM role (metadata answered {})",
                r.status
            ));
        }
        Ok(String::from_utf8_lossy(&r.body).to_string())
    };
    let role = get("")?;
    let role = role.lines().next().unwrap_or("").trim();
    if role.is_empty() {
        return Err("the instance has no IAM role".into());
    }
    let v: Value =
        serde_json::from_str(&get(role)?).map_err(|_| "instance credentials are not JSON")?;
    from_json(&v, "Token")
}

#[cfg(test)]
mod tests {
    use super::super::tests::{env_of, fake};
    use super::*;

    fn cfg(endpoint: &str) -> super::super::AwsConfig {
        super::super::AwsConfig {
            region: "eu-west-1".into(),
            endpoint: endpoint.into(),
        }
    }

    #[test]
    fn gets_secrets_and_decrypts_signed() {
        let (base, seen) = fake(|s| {
            let target = s
                .head
                .lines()
                .find_map(|l| l.strip_prefix("x-amz-target: "))
                .unwrap_or("");
            match target {
                "secretsmanager.GetSecretValue" if s.body.contains(r#""SecretId":"prod/db""#) => (
                    200,
                    r#"{"SecretString":"{\"password\":\"pw1\"}","VersionId":"v-9"}"#.into(),
                ),
                "secretsmanager.GetSecretValue" => (
                    400,
                    r#"{"__type":"ResourceNotFoundException","Message":"Secrets Manager can't find the specified secret."}"#.into(),
                ),
                // "c2VjcmV0" is "secret".
                "TrentService.Decrypt" => (200, r#"{"Plaintext":"c2VjcmV0","KeyId":"arn:k"}"#.into()),
                _ => (400, "{}".into()),
            }
        });
        let env = env_of(&[
            ("AWS_ACCESS_KEY_ID", "AKID"),
            ("AWS_SECRET_ACCESS_KEY", "sk"),
            ("AWS_SESSION_TOKEN", "st"),
        ]);
        let c = Client::new(Some(&cfg(&base)), &env).unwrap();
        let f = c.secret("prod/db", Some("password")).unwrap();
        assert_eq!(
            (f.value.as_str(), f.version.as_deref()),
            ("pw1", Some("v-9"))
        );
        let e = c.secret("other", None).unwrap_err();
        assert!(e.contains("400: Secrets Manager can't find"), "{e}");
        assert_eq!(c.decrypt("AQID").unwrap().value, "secret");
        let first = seen.lock().unwrap()[0].head.clone();
        assert!(
            first.contains("Credential=AKID/")
                && first.contains("/eu-west-1/secretsmanager/aws4_request"),
            "{first}"
        );
        assert!(
            first.contains(
                "SignedHeaders=content-type;host;x-amz-date;x-amz-security-token;x-amz-target"
            ),
            "{first}"
        );
        assert!(first.contains("x-amz-security-token: st"));
    }

    #[test]
    fn finds_credentials_in_order() {
        // The container agent.
        let (ecs, seen) = fake(|s| {
            if s.line.starts_with("GET /creds ") {
                (
                    200,
                    r#"{"AccessKeyId":"ECS","SecretAccessKey":"s","Token":"t"}"#.into(),
                )
            } else {
                (404, String::new())
            }
        });
        let env = env_of(&[
            ("AWS_REGION", "us-east-2"),
            ("AWS_CONTAINER_CREDENTIALS_RELATIVE_URI", "/creds"),
        ]);
        let c = Client::with_local(None, &env, &ecs, "http://127.0.0.1:9").unwrap();
        assert_eq!(
            (c.creds.key_id.as_str(), c.region.as_str()),
            ("ECS", "us-east-2")
        );
        // EKS Pod Identity: full URI with a token.
        let env = env_of(&[
            ("AWS_REGION", "us-east-2"),
            (
                "AWS_CONTAINER_CREDENTIALS_FULL_URI",
                &format!("{ecs}/creds"),
            ),
            ("AWS_CONTAINER_AUTHORIZATION_TOKEN", "pod-tok"),
        ]);
        Client::with_local(None, &env, "http://127.0.0.1:9", "http://127.0.0.1:9").unwrap();
        assert!(
            seen.lock().unwrap()[1]
                .head
                .contains("authorization: pod-tok")
        );

        // IMDSv2.
        let (imds, _) = fake(|s| match s.line.as_str() {
            l if l.starts_with("PUT /latest/api/token ") => (200, "imds-tok".into()),
            l if !s.head.contains("x-aws-ec2-metadata-token: imds-tok") => (401, l.into()),
            l if l.starts_with("GET /latest/meta-data/iam/security-credentials/ ") => {
                (200, "gw-role\n".into())
            }
            l if l.starts_with("GET /latest/meta-data/iam/security-credentials/gw-role ") => (
                200,
                r#"{"Code":"Success","AccessKeyId":"EC2","SecretAccessKey":"s","Token":"t"}"#
                    .into(),
            ),
            _ => (404, String::new()),
        });
        let c =
            Client::with_local(Some(&cfg("")), &env_of(&[]), "http://127.0.0.1:9", &imds).unwrap();
        assert_eq!(c.creds.key_id, "EC2");

        // Web identity.
        let (sts, seen) = fake(|s| {
            assert!(
                s.body.contains("Action=AssumeRoleWithWebIdentity"),
                "{}",
                s.body
            );
            assert!(s.body.contains("WebIdentityToken=jwt-1"), "{}", s.body);
            (200, "<AssumeRoleWithWebIdentityResponse><Credentials><AccessKeyId>WEB</AccessKeyId><SecretAccessKey>s</SecretAccessKey><SessionToken>t</SessionToken></Credentials></AssumeRoleWithWebIdentityResponse>".into())
        });
        let tok = std::env::temp_dir().join(format!("dwarpal-aws-jwt-{}", std::process::id()));
        std::fs::write(&tok, "jwt-1\n").unwrap();
        let env = env_of(&[
            ("AWS_WEB_IDENTITY_TOKEN_FILE", tok.to_str().unwrap()),
            ("AWS_ROLE_ARN", "arn:aws:iam::1:role/gw"),
        ]);
        let c = Client::with_local(
            Some(&cfg(&sts)),
            &env,
            "http://127.0.0.1:9",
            "http://127.0.0.1:9",
        )
        .unwrap();
        assert_eq!(c.creds.key_id, "WEB");
        assert!(
            seen.lock().unwrap()[0]
                .body
                .contains("RoleArn=arn%3Aaws%3Aiam%3A%3A1%3Arole%2Fgw")
        );
        let _ = std::fs::remove_file(&tok);

        // None at all, and no region.
        let e = Client::with_local(
            Some(&cfg("")),
            &env_of(&[]),
            "http://127.0.0.1:9",
            "http://127.0.0.1:9",
        )
        .err()
        .unwrap();
        assert!(e.contains("no credentials"), "{e}");
        assert!(
            Client::new(None, &env_of(&[]))
                .err()
                .unwrap()
                .contains("region")
        );
    }
}
