use crate::Error;
use std::io::Read;
use std::time::Duration;
use ureq::ResponseExt;

/// How a release is reached.
pub trait Transport {
    /// Where a request for `url` ends up, once every redirect is followed.
    /// `None` when nothing is there.
    fn locate(&self, url: &str) -> Result<Option<String>, Error>;
    /// What is at `url`; `None` when nothing is.
    fn open(&self, url: &str) -> Result<Option<Box<dyn Read>>, Error>;
}

/// The network.
#[derive(Debug, Clone)]
pub struct Http {
    agent: ureq::Agent,
}

impl Http {
    /// Only over HTTPS, redirects included.
    pub fn secure() -> Self {
        Self::new(true)
    }

    /// Over plain HTTP as well, for a server on this machine.
    #[doc(hidden)]
    pub fn insecure() -> Self {
        Self::new(false)
    }

    fn new(https_only: bool) -> Self {
        let config = ureq::Agent::config_builder()
            .https_only(https_only)
            .user_agent("arto")
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_global(Some(Duration::from_secs(600)))
            .build();
        Self {
            agent: config.into(),
        }
    }

    fn get(&self, url: &str) -> Result<Option<ureq::http::Response<ureq::Body>>, Error> {
        match self.agent.get(url).call() {
            Ok(response) => Ok(Some(response)),
            Err(ureq::Error::StatusCode(404)) => Ok(None),
            Err(error) => Err(Error::Unreachable(error.to_string())),
        }
    }
}

impl Transport for Http {
    fn locate(&self, url: &str) -> Result<Option<String>, Error> {
        Ok(self
            .get(url)?
            .map(|response| response.get_uri().to_string()))
    }

    fn open(&self, url: &str) -> Result<Option<Box<dyn Read>>, Error> {
        Ok(self.get(url)?.map(|response| {
            let reader: Box<dyn Read> = Box::new(response.into_body().into_reader());
            reader
        }))
    }
}
