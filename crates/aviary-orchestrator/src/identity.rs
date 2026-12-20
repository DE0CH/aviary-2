use aviary_contracts::{Ed25519Jwk, JwkSet, SandboxIdentityClaims};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::Utc;
use ed25519_dalek::SigningKey;
use ed25519_dalek::pkcs8::EncodePrivateKey;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rand::rngs::OsRng;
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub struct SandboxSigner {
    issuer: String,
    kid: String,
    encoding_key: EncodingKey,
    public_x_b64url: String,
}

impl SandboxSigner {
    pub fn generate(issuer: impl Into<String>) -> anyhow::Result<Self> {
        let signing_key = SigningKey::generate(&mut OsRng);
        let pkcs8_der = signing_key.to_pkcs8_der()?;
        let encoding_key = EncodingKey::from_ed_der(pkcs8_der.as_bytes());

        let verifying_key = signing_key.verifying_key();
        let pub_bytes = verifying_key.to_bytes();
        let public_x_b64url = URL_SAFE_NO_PAD.encode(pub_bytes);

        let mut hasher = Sha256::new();
        hasher.update(pub_bytes);
        let kid = hex::encode(&hasher.finalize()[..8]);

        Ok(Self {
            issuer: issuer.into(),
            kid,
            encoding_key,
            public_x_b64url,
        })
    }

    pub fn jwk_set(&self) -> JwkSet {
        JwkSet {
            keys: vec![Ed25519Jwk {
                kty: "OKP".to_string(),
                crv: "Ed25519".to_string(),
                alg: "EdDSA".to_string(),
                key_use: "sig".to_string(),
                kid: self.kid.clone(),
                x: self.public_x_b64url.clone(),
            }],
        }
    }

    pub fn mint_sandbox_token(
        &self,
        sandbox_id: Uuid,
        conversation_id: Uuid,
        user_id: &str,
        lease_epoch: i64,
        contract_version: &str,
        ttl_secs: i64,
    ) -> anyhow::Result<String> {
        let now = Utc::now().timestamp();
        let claims = SandboxIdentityClaims {
            iss: self.issuer.clone(),
            sub: sandbox_id.to_string(),
            aud: "aviary-gateway".to_string(),
            iat: now,
            exp: now + ttl_secs,
            jti: Uuid::new_v4().to_string(),
            sandbox_id,
            conversation_id,
            user_id: user_id.to_string(),
            lease_epoch,
            contract_version: contract_version.to_string(),
        };

        let mut header = Header::new(Algorithm::EdDSA);
        header.kid = Some(self.kid.clone());

        let token = encode(&header, &claims, &self.encoding_key)?;
        Ok(token)
    }
}
