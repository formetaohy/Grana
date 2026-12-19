use crate::Error;

const SCHEMES: [&str; 2] = ["http://", "https://"];
const S3_SCHEME: &str = "s3://";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scheme {
    Http,
    S3,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    base: String,
    scheme: Scheme,
}

impl Target {
    pub fn parse(location: &str) -> Result<Self, Error> {
        let trimmed = location.trim();
        if let Some(rest) = trimmed.strip_prefix(S3_SCHEME) {
            if trimmed
                .chars()
                .any(|character| character.is_whitespace() || character.is_control())
            {
                return Err(Error::Url {
                    url: location.to_string(),
                    detail: "the url carries whitespace".to_string(),
                });
            }
            let (bucket, _) = rest.split_once('/').unwrap_or((rest, ""));
            if bucket.is_empty() {
                return Err(Error::Url {
                    url: location.to_string(),
                    detail: "the url names no bucket".to_string(),
                });
            }
            return Ok(Self {
                base: format!("s3://{}", rest.trim_end_matches('/')),
                scheme: Scheme::S3,
            });
        }
        let host = SCHEMES
            .iter()
            .find_map(|scheme| trimmed.strip_prefix(scheme))
            .ok_or_else(|| Error::Scheme {
                location: location.to_string(),
            })?;
        if trimmed
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
        {
            return Err(Error::Url {
                url: location.to_string(),
                detail: "the url carries whitespace".to_string(),
            });
        }
        if host.trim_matches('/').is_empty() {
            return Err(Error::Url {
                url: location.to_string(),
                detail: "the url names no host".to_string(),
            });
        }
        Ok(Self {
            base: format!("{}/", trimmed.trim_end_matches('/')),
            scheme: Scheme::Http,
        })
    }

    pub fn join(&self, key: &str) -> String {
        match self.scheme {
            Scheme::Http => format!("{}{}", self.base, key.trim_start_matches('/')),
            Scheme::S3 => format!("{}/{}", self.base, key.trim_start_matches('/')),
        }
    }

    pub fn display(&self) -> &str {
        match self.scheme {
            Scheme::Http => self.base.trim_end_matches('/'),
            Scheme::S3 => &self.base,
        }
    }

    pub fn s3_parts(&self) -> Option<(&str, &str)> {
        if self.scheme != Scheme::S3 {
            return None;
        }
        let rest = self.base.strip_prefix(S3_SCHEME)?;
        Some(match rest.split_once('/') {
            Some((bucket, key)) => (bucket, key),
            None => (rest, ""),
        })
    }
}
