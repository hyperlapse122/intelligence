use crate::Http;
use http::{Request, Response};
use std::time::Duration;

/// A client for app servers and workers that run natively.
pub fn http() -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(90))
        .redirect(reqwest::redirect::Policy::none())
        .build()
}

impl Http for reqwest::Client {
    type Error = reqwest::Error;
    async fn send(&self, request: Request<Vec<u8>>) -> Result<Response<Vec<u8>>, Self::Error> {
        let answer = self.execute(request.try_into()?).await?;
        let status = answer.status();
        let mut response = Response::new(answer.bytes().await?.to_vec());
        *response.status_mut() = status;
        Ok(response)
    }
}
