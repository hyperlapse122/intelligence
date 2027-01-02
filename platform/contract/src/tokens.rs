//! What a deployment accepts from its issuer.
use crate::issuer::{API, Deployment, MockIssuer, NOW, TENANT, TestKey, WEB, token, with};
use crate::lab::{Lab, settings};
use crate::world::{Case, Check, Fail, Future, World, case, refused, same};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use futures_util::future::{Either, join, join_all, select};
use platform_identity::{
    ApiRequest, Error, Host, Http, HttpRequest, HttpResponse, Identity, Issuer, Unreachable,
    WebRequest,
};
use platform_vault::Keyring;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};

pub fn cases() -> Vec<Case> {
    vec![
        case!(only_a_right_token_proves_a_person),
        case!(a_deployment_refuses_the_tokens_of_the_other),
        case!(an_id_token_belongs_to_one_sign_in),
        case!(keys_of_the_issuer_rotate),
        case!(wrong_settings_do_not_start),
        case!(unknown_keys_ask_the_issuer_once_a_minute),
    ]
}

/// The answer to an app with this token and no device. A proven person lacks only the device.
async fn api(lab: &Lab<'_>, now: i64, token: Option<&str>) -> Result<(), Error> {
    let request = ApiRequest {
        token,
        device: None,
    };
    let answer = lab.identity.device(&lab.host_at(now), &request).await;
    match answer {
        Err(Error::Forbidden("device")) => Ok(()),
        other => other.map(drop),
    }
}
/// The answer to a browser of the first administrator with this assertion.
async fn web(lab: &Lab<'_>, cookies: &str, assertion: &str) -> Result<(), Error> {
    let request = WebRequest {
        cookies: Some(cookies),
        assertion: Some(assertion),
        ..WebRequest::default()
    };
    lab.identity.session(&lab.host(), &request).await.map(drop)
}
const NOT_SIGNED: &str = "signature, issuer or audience";

/// Changes to good claims, and the reason of the refusal.
fn wrong_for_all() -> Vec<(Value, &'static str)> {
    vec![
        (json!({"aud": "someone-else"}), NOT_SIGNED),
        (json!({"aud": null}), NOT_SIGNED),
        (json!({"iss": "https://issuer.example.com"}), NOT_SIGNED),
        (json!({"iss": null}), NOT_SIGNED),
        (json!({"exp": null}), NOT_SIGNED),
        (json!({"exp": NOW - 30}), "time"),
        (json!({"nbf": NOW + 31}), "time"),
        (json!({"iat": NOW + 31}), "time"),
    ]
}
async fn only_a_right_token_proves_a_person(w: &World<'_>) -> Check {
    let mut tried = 0;
    for deployment in Deployment::BOTH {
        let lab = Lab::new(w, deployment).await?;
        let good = lab.issuer.app_claims(&lab.subject("root"));
        let mut wrong = wrong_for_all();
        wrong.extend(match deployment {
            Deployment::Personal => vec![
                (json!({"aud": [WEB]}), NOT_SIGNED),
                (
                    json!({"iss": "https://other.cloudflareaccess.com"}),
                    NOT_SIGNED,
                ),
                (json!({"type": "org"}), "kind of token"),
                (json!({"type": null}), "kind of token"),
                // The token of a service.
                (json!({"sub": "", "common_name": "robot"}), "no person"),
                (json!({"sub": null}), "no person"),
            ],
            Deployment::Company => vec![
                (json!({"aud": WEB}), NOT_SIGNED),
                (
                    json!({"tid": "99999999-2222-4333-8444-555555555555"}),
                    "tenant",
                ),
                (json!({"tid": null}), "tenant"),
                (json!({"scp": "openid app.used"}), "scope"),
                // The token of an app that acts for nobody.
                (json!({"scp": null, "roles": ["app.use"]}), "scope"),
                (json!({"oid": null}), "no person"),
                (json!({"oid": ""}), "no person"),
            ],
        });
        for (change, why) in wrong {
            let token = lab.issuer.sign(&with(good.clone(), &change));
            let what = format!("{deployment:?} {change}");
            refused(
                &what,
                api(&lab, NOW, Some(&token)).await,
                &Error::SignIn(why),
            )?;
            tried += 1;
        }
        // The edges of the clock, and the good token itself.
        for change in [
            json!({}),
            json!({"exp": NOW - 29}),
            json!({"nbf": NOW + 30}),
        ] {
            let token = lab.issuer.sign(&with(good.clone(), &change));
            api(&lab, NOW, Some(&token)).await?;
        }

        let signed = lab.issuer.sign(&good);
        let (_, rest) = signed.split_once('.').unwrap_or_default();
        let header = |header: Value| format!("{}.{rest}", BASE64.encode(header.to_string()));
        let changed = signed.replace('.', ".e30");
        for (what, token, why) in [
            ("nothing", None, "no token"),
            ("no token at all", Some("hello".into()), "not a token"),
            ("changed claims", Some(changed), NOT_SIGNED),
            (
                "the key of a stranger",
                Some(token(TestKey::Stranger, "first", &good)),
                NOT_SIGNED,
            ),
            (
                "an unknown key",
                Some(token(TestKey::Stranger, "stranger", &good)),
                "key",
            ),
            (
                "no key id",
                Some(header(json!({"alg": "RS256"}))),
                "no key id",
            ),
            (
                "another algorithm",
                Some(header(json!({"alg": "HS256", "kid": "first"}))),
                "algorithm",
            ),
            (
                "no algorithm",
                Some(header(json!({"alg": "none", "kid": "first"}))),
                "not a token",
            ),
        ] {
            let answer = api(&lab, NOW, token.as_deref()).await;
            refused(what, answer, &Error::SignIn(why))?;
            tried += 1;
        }
    }

    // Access asserts the person again on every request of a browser.
    let lab = Lab::new(w, Deployment::Personal).await?;
    let browser = lab.sign_in("root", None).await?;
    let good = lab.issuer.web_claims(&lab.subject("root"));
    web(&lab, &browser.cookies, &lab.issuer.sign(&good)).await?;
    for (change, why) in wrong_for_all().into_iter().chain([
        (json!({"aud": [API]}), NOT_SIGNED),
        (json!({"sub": ""}), "no person"),
    ]) {
        let token = lab.issuer.sign(&with(good.clone(), &change));
        let answer = web(&lab, &browser.cookies, &token).await;
        refused(&format!("web {change}"), answer, &Error::SignIn(why))?;
        tried += 1;
    }
    Ok(format!("{tried} wrong tokens"))
}

async fn a_deployment_refuses_the_tokens_of_the_other(w: &World<'_>) -> Check {
    let personal = Lab::new(w, Deployment::Personal).await?;
    let company = Lab::new(w, Deployment::Company).await?;
    for (lab, other) in [(&personal, &company), (&company, &personal)] {
        api(lab, NOW, Some(&lab.app_token("root"))).await?;
        // Both mock issuers sign with the same key, so the claims alone decide.
        let answer = api(lab, NOW, Some(&other.app_token("root"))).await;
        refused("the other issuer", answer, &Error::SignIn(NOT_SIGNED))?;
    }
    // An assertion is no way into the company, and a redirect none into the personal deployment.
    let assertion = personal.assertion("root");
    let request = WebRequest {
        assertion: assertion.as_deref(),
        origin: Some(crate::issuer::ORIGIN),
        ..WebRequest::default()
    };
    let host = company.host();
    let opened = company
        .identity
        .open_session(&host, &request, "address", None)
        .await;
    refused(
        "an assertion in the company",
        opened,
        &Error::SignIn("no such sign-in here"),
    )?;
    let begun = personal.at_issuer("root", None).await;
    refused(
        "a redirect in the personal deployment",
        begun,
        &Error::Forbidden("issuer"),
    )?;
    Ok(String::new())
}

async fn an_id_token_belongs_to_one_sign_in(w: &World<'_>) -> Check {
    let lab = Lab::new(w, Deployment::Company).await?;
    let browser = lab.sign_in("root", None).await?;
    lab.visit(&browser).await?;
    let mut wrong = wrong_for_all();
    wrong.extend([
        (json!({"aud": API}), NOT_SIGNED),
        (json!({"nonce": "of another sign-in"}), "nonce"),
        (json!({"nonce": null}), "nonce"),
        (
            json!({"tid": "99999999-2222-4333-8444-555555555555"}),
            "tenant",
        ),
        (
            json!({"iss": format!("https://login.microsoftonline.com/{}/v2.0", TENANT.replace('1', "9"))}),
            NOT_SIGNED,
        ),
        (json!({"oid": null}), "no person"),
    ]);
    let count = wrong.len();
    for (change, why) in wrong {
        lab.issuer.spoil_id_tokens(change.clone());
        let answer = lab.sign_in("root", None).await.map(drop);
        // Without these it is no ID token at all.
        let missing = |name| change.get(name).is_some_and(Value::is_null);
        let want = if missing("iss") || missing("exp") {
            Error::Issuer("code")
        } else {
            Error::SignIn(why)
        };
        refused(&change.to_string(), answer, &want)?;
    }
    Ok(format!("{count} wrong ID tokens"))
}

async fn keys_of_the_issuer_rotate(w: &World<'_>) -> Check {
    for deployment in Deployment::BOTH {
        let lab = Lab::new(w, deployment).await?;
        let claims = with(
            lab.issuer.app_claims(&lab.subject("root")),
            &json!({"exp": NOW + 10_000}),
        );
        let old = lab.issuer.sign(&claims);
        for _ in 0..3 {
            api(&lab, NOW, Some(&old)).await?;
        }
        same("requests for keys", &lab.issuer.keys_asked(), &1)?;
        lab.issuer.rotate();
        let new = lab.issuer.sign(&claims);
        let no = Error::SignIn("key");
        // Made-up key ids must not turn into a flood of requests to the issuer.
        refused(
            "a new key too soon",
            api(&lab, NOW + 59, Some(&new)).await,
            &no,
        )?;
        same("requests for keys", &lab.issuer.keys_asked(), &1)?;
        api(&lab, NOW + 60, Some(&new)).await?;
        same("requests for keys", &lab.issuer.keys_asked(), &2)?;
        refused("the old key", api(&lab, NOW + 60, Some(&old)).await, &no)?;

        // Known keys bridge an hour without the issuer and no more.
        lab.issuer.set_down(true);
        api(&lab, NOW + 60 + 3_599, Some(&new)).await?;
        let late = api(&lab, NOW + 60 + 3_600, Some(&new)).await;
        refused("keys of an hour ago", late, &Error::Issuer("keys"))?;
        lab.issuer.set_down(false);
        api(&lab, NOW + 60 + 3_660, Some(&new)).await?;
    }
    Ok(String::new())
}

async fn wrong_settings_do_not_start(w: &World<'_>) -> Check {
    let good = |deployment| settings(deployment, "root".into());
    let mut wrong = Vec::new();
    let mut one_application = good(Deployment::Personal);
    if let Issuer::Access { web, api, .. } = &mut one_application.issuer {
        api.clone_from(web);
    }
    wrong.push(("one Access application", one_application));
    let mut elsewhere = good(Deployment::Personal);
    if let Issuer::Access { team, .. } = &mut elsewhere.issuer {
        *team = "example.com".into();
    }
    wrong.push(("another team domain", elsewhere));
    let mut any_tenant = good(Deployment::Company);
    if let Issuer::Entra { tenant, .. } = &mut any_tenant.issuer {
        *tenant = "common".into();
    }
    wrong.push(("every tenant", any_tenant));
    let mut nobody = good(Deployment::Company);
    nobody.first_administrator.clear();
    wrong.push(("no administrator", nobody));
    let mut plain = good(Deployment::Personal);
    plain.origin = "http://app.example.com".into();
    wrong.push(("an origin without TLS", plain));
    for (what, settings) in wrong {
        let keyring = Keyring::new("contract", [(1, [7; 32])])?;
        let started = Identity::start(w.store, w.entropy, keyring, settings).await;
        if !matches!(started, Err(Error::Settings(_))) {
            return Err(Fail::Violation(format!("{what} was accepted")));
        }
    }
    Ok(String::new())
}

/// An issuer that takes its time, as a real one does.
struct Slow<'a> {
    w: &'a World<'a>,
    issuer: &'a MockIssuer,
    asked: AtomicUsize,
}
impl Http for Slow<'_> {
    fn send(&self, request: HttpRequest) -> Future<'static, Result<HttpResponse, Unreachable>> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        let (wait, answer) = ((self.w.pause)(300), self.issuer.send(request));
        Box::pin(async move {
            wait.await;
            answer.await
        })
    }
}
async fn unknown_keys_ask_the_issuer_once_a_minute(w: &World<'_>) -> Check {
    for deployment in Deployment::BOTH {
        let lab = Lab::new(w, deployment).await?;
        let slow = Slow {
            w,
            issuer: &lab.issuer,
            asked: AtomicUsize::new(0),
        };
        let claims = with(
            lab.issuer.app_claims(&lab.subject("root")),
            &json!({"exp": NOW + 10_000}),
        );
        let good = lab.issuer.sign(&claims);
        let made_up: Vec<_> = (0..10)
            .map(|i| token(TestKey::Stranger, &format!("made-up-{i}"), &claims))
            .collect();
        let ask = async |now: i64, token: &str| {
            let host = Host {
                http: &slow,
                now,
                ..lab.host()
            };
            let request = ApiRequest {
                token: Some(token),
                device: None,
            };
            match lab.identity.device(&host, &request).await {
                Err(Error::Forbidden("device")) => Ok(()),
                other => other.map(drop),
            }
        };
        let no = Error::SignIn("key");
        let down = Error::Issuer("keys");
        let asked = |n: usize| same("requests", &slow.asked.load(Ordering::SeqCst), &n);

        // The first requests of a new process wait for one answer.
        let (right, wrong) = join(
            join_all((0..10).map(|_| ask(NOW, &good))),
            join_all(made_up.iter().map(|token| ask(NOW, token))),
        )
        .await;
        asked(1)?;
        for answer in right {
            answer?;
        }
        for answer in wrong {
            refused("a made-up key", answer, &no)?;
        }
        let minute = NOW + 60;
        join_all(made_up.iter().map(|token| ask(minute, token))).await;
        asked(2)?;

        // A good token does not wait for the question that a made-up one started.
        let minute = NOW + 120;
        let fake = Box::pin(ask(minute, &made_up[0]));
        let answered = match select(fake, Box::pin(ask(minute, &good))).await {
            Either::Left(_) => false,
            Either::Right((answer, _)) => answer.is_ok(),
        };
        same("the good token came first", &answered, &true)?;
        // Whoever asked has left by now, and the next one gets the answer to that question.
        refused("a made-up key", ask(minute, &made_up[1]).await, &no)?;
        asked(3)?;

        // No answer counts as well, and the known key goes on.
        lab.issuer.set_down(true);
        for token in &made_up {
            let answer = ask(NOW + 180, token).await;
            refused("no answer", answer, &down)?;
        }
        ask(NOW + 180, &good).await?;
        asked(4)?;
        lab.issuer.set_down(false);
        refused("too soon", ask(NOW + 239, &made_up[0]).await, &down)?;
        asked(4)?;
        refused("a made-up key", ask(NOW + 240, &made_up[0]).await, &no)?;
        asked(5)?;
    }
    Ok("10 unknown keys at a time".into())
}
