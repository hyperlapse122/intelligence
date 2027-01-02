use crate::note::{NOTES, TASK};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use harness_client::{Client, Error as RunError, Http, Signer};
use platform_identity::{Error, Id, Identity, Issuer, Secret, Settings, Store};
use platform_vault::{Entropy, Keyring};

/// One deployment. A process keeps one, because it caches the keys of the issuer.
pub struct App {
    pub(crate) identity: Identity,
    signer: Signer,
    harness: String,
    route: String,
}
impl App {
    /// `setting` finds a value by its name. A wrong one is reported by name and never by value.
    pub async fn start(
        db: &dyn Store,
        entropy: &dyn Entropy,
        setting: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Self, Error> {
        let get = |name: &'static str| {
            let value = setting(name).filter(|v| !v.is_empty());
            value.ok_or(Error::Settings(name))
        };
        let id = get("APP_ID")?;
        let origin = get("ORIGIN")?;
        let key = BASE64.decode(get("DATA_KEY")?).ok();
        let key = key.and_then(|k| <[u8; 32]>::try_from(k).ok());
        let keyring = Keyring::new(&id, [(1, key.ok_or(Error::Settings("DATA_KEY"))?)])?;
        let signer = Signer::new(
            &id,
            &get("HARNESS_ENVIRONMENT")?,
            &get("HARNESS_KEY_ID")?,
            &get("HARNESS_KEY")?,
            &get("HARNESS_SEAL")?,
        );
        let issuer = if setting("ENTRA_TENANT").is_some() {
            Issuer::Entra {
                tenant: get("ENTRA_TENANT")?,
                api: get("ENTRA_API")?,
                scope: get("ENTRA_SCOPE")?,
                web: get("ENTRA_WEB")?,
                secret: Secret::new(get("ENTRA_SECRET")?),
                redirect: format!("{origin}/v1/sign-in/done"),
            }
        } else {
            Issuer::Access {
                team: get("ACCESS_TEAM")?,
                web: get("ACCESS_WEB")?,
                api: get("ACCESS_API")?,
            }
        };
        let settings = Settings {
            issuer,
            origin,
            first_administrator: get("FIRST_ADMINISTRATOR")?,
            app: &TASK,
            features: &[NOTES],
            personal_reading: NOTES,
        };
        Ok(Self {
            signer: signer.ok_or(Error::Settings("APP_ID or a HARNESS key"))?,
            harness: get("HARNESS_URL")?,
            route: get("HARNESS_ROUTE")?,
            identity: Identity::start(db, entropy, keyring, settings).await?,
        })
    }

    /// The runs of one person. The harness keeps them apart from those of every other app.
    pub(crate) fn runs<H: Http>(
        &self,
        http: H,
        person: &Id,
    ) -> Result<Client<H>, RunError<H::Error>> {
        let signer = self.signer.clone();
        Client::new(http, signer, &self.harness, person.as_str(), &self.route)
    }
}
