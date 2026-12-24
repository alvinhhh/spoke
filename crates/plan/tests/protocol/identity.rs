//! ID token validation with real signatures.

use crate::fixture::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use rsa::sha2::{Digest, Sha256};
use serde_json::{Value, json};
use spoke_plan::*;
use std::sync::Arc;

fn rejected(world: &World) -> &'static str {
    let error = world.try_sign_in(SignIn::new(sample())).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::IdentityRejected);
    assert!(hold(&world.store.items).is_empty(), "nothing may be stored");
    error.reason().unwrap()
}

#[test]
fn every_claim_is_checked() {
    type Edit = fn(&mut Value);
    let cases: [(&str, Edit); 14] = [
        ("time", |claims| claims["exp"] = (NOW - 61).into()),
        ("time", |claims| claims["iat"] = (NOW + 61).into()),
        ("nonce", |claims| claims["nonce"] = "another-attempt".into()),
        ("nonce", |claims| {
            claims.as_object_mut().unwrap().remove("nonce");
        }),
        ("issuer", |claims| {
            claims["iss"] = "https://auth.openai.com/".into()
        }),
        ("issuer", |claims| {
            claims["iss"] = "https://evil.example".into()
        }),
        ("audience", |claims| {
            claims["aud"] = json!(["oaiapp_workspace_two_BBBB"]);
        }),
        // Our ID next to an audience we do not know.
        ("audience", |claims| {
            claims["aud"] = json!(["oaiapp_workspace_one_AAAA", "someone-else"]);
        }),
        ("authorized_party", |claims| {
            claims["azp"] = "someone-else".into()
        }),
        ("subject", |claims| claims["sub"] = "  ".into()),
        ("subject", |claims| claims["sub"] = "x".repeat(256).into()),
        // The access token was swapped for another one.
        ("access_token_hash", |claims| {
            claims["at_hash"] = B64.encode(&Sha256::digest("other")[..16]).into();
        }),
        ("signature", |_| {}),
        ("signature", |_| {}),
    ];
    for (at, (reason, edit)) in cases.into_iter().enumerate() {
        let world = World::new();
        world.api.server().twist = Some(Arc::new(move |_, claims| edit(claims)));
        world.api.server().forge = match at {
            // Change the subject but keep the old signature.
            12 => Some(Arc::new(|token: String, claims: &Value| {
                let mut claims = claims.clone();
                claims["sub"] = "somebody-else".into();
                let parts: Vec<_> = token.split('.').collect();
                format!(
                    "{}.{}.{}",
                    parts[0],
                    B64.encode(claims.to_string()),
                    parts[2]
                )
            })),
            // Signed by an unknown key that reuses a trusted key ID.
            13 => Some(Arc::new(|_, claims: &Value| {
                let header = json!({"alg": "RS256", "kid": signer(0).kid});
                signer(1).sign(&header, claims)
            })),
            _ => None,
        };
        assert_eq!(rejected(&world), reason, "case {at}");
    }
}

#[test]
fn small_clock_differences_are_accepted() {
    for (iat, exp) in [(NOW + 59, NOW + 3600), (NOW - 3600, NOW - 59)] {
        let world = World::new();
        world.api.server().twist = Some(Arc::new(move |_, claims| {
            claims["iat"] = iat.into();
            claims["exp"] = exp.into();
        }));
        assert!(world.try_sign_in(SignIn::new(sample())).is_ok());
    }
}

#[test]
fn only_rs256_signatures_count() {
    // `none` with no signature.
    let world = World::new();
    world.api.server().forge = Some(Arc::new(|_, claims| {
        format!("{}.", signing_input(&json!({"alg": "none"}), claims))
    }));
    assert_eq!(rejected(&world), "signature");

    // HS256 keyed with public bytes, the classic algorithm confusion.
    let world = World::new();
    world.api.server().forge = Some(Arc::new(|_, claims| {
        let header = json!({"alg": "HS256", "kid": signer(0).kid});
        let input = signing_input(&header, claims);
        let mac = Sha256::digest([signer(0).public_bytes(), input.clone().into_bytes()].concat());
        format!("{input}.{}", B64.encode(mac))
    }));
    assert_eq!(rejected(&world), "signature");
}

#[test]
fn a_rotated_key_is_fetched_once() {
    let world = World::new();
    world.sign_in();
    assert_eq!(world.api.requests("/jwks.json").len(), 1);
    {
        let mut server = world.api.server();
        server.sign_with = 1;
        server.published = vec![0, 1];
    }
    world.sign_in();
    assert_eq!(world.api.requests("/jwks.json").len(), 2);

    // A key that is never published fails after one more look, not a loop.
    world.api.server().published = vec![0];
    let world = World::new();
    world.api.server().sign_with = 1;
    assert_eq!(rejected(&world), "unknown_key");
    assert_eq!(world.api.requests("/jwks.json").len(), 2);
}

#[test]
fn an_unverified_email_is_reported_as_unverified() {
    let world = World::new();
    world.api.server().twist = Some(Arc::new(|_, claims| {
        claims["email_verified"] = false.into();
        claims.as_object_mut().unwrap().remove("name");
    }));
    let info = world.try_sign_in(SignIn::new(sample())).unwrap().connection;
    assert!(!info.email_verified);
    assert_eq!(info.name, None);
}

#[test]
fn a_response_without_an_id_token_is_refused() {
    let world = World::new();
    world.api.server().change = Some(Arc::new(|body| {
        body.as_object_mut().unwrap().remove("id_token");
    }));
    assert_eq!(rejected(&world), "missing");
}
