//! This file implements the `POST /v0/check_email` endpoint.

use check_if_email_exists::smtp::verif_method::VerifMethod;
use check_if_email_exists::{check_email, CheckEmailInput, CheckEmailInputProxy, LOG_TARGET};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use warp::{http, Filter};

use super::backwardcompat::{BackwardCompatHotmailB2CVerifMethod, BackwardCompatYahooVerifMethod};
use crate::config::BackendConfig;
use crate::http::{check_header, ReacherResponseError};

/// The request body for the `POST /v0/check_email` endpoint.
#[derive(Debug, Default, Deserialize, Serialize)]
pub struct CheckEmailRequest {
	pub to_email: String,
	pub from_email: Option<String>,
	pub hello_name: Option<String>,
	pub proxy: Option<CheckEmailInputProxy>,
	pub smtp_timeout: Option<Duration>,
	pub smtp_port: Option<u16>,
	// The following fields are for backward compatibility.
	pub yahoo_verif_method: Option<BackwardCompatYahooVerifMethod>,
	pub hotmailb2c_verif_method: Option<BackwardCompatHotmailB2CVerifMethod>,
}

impl CheckEmailRequest {
	pub fn to_check_email_input(&self, config: Arc<BackendConfig>) -> CheckEmailInput {
		let allow_overrides = config.allow_client_overrides;
		let hello_name = if allow_overrides {
			self.hello_name
				.clone()
				.unwrap_or_else(|| config.hello_name.clone())
		} else {
			config.hello_name.clone()
		};
		let from_email = if allow_overrides {
			self.from_email
				.clone()
				.unwrap_or_else(|| config.from_email.clone())
		} else {
			config.from_email.clone()
		};
		let smtp_timeout = if allow_overrides {
			self.smtp_timeout
				.or_else(|| config.smtp_timeout.map(Duration::from_secs))
		} else {
			config.smtp_timeout.map(Duration::from_secs)
		};
		let smtp_port = if allow_overrides {
			self.smtp_port.unwrap_or(25)
		} else {
			25
		};
		let retries = 1;

		let effective_proxy = if allow_overrides {
			self.proxy.as_ref()
		} else {
			None
		};

		let mut verif_method = if let Some(proxy) = effective_proxy {
			VerifMethod::new_with_same_config_for_all(
				Some(proxy.clone()),
				hello_name.clone(),
				from_email.clone(),
				smtp_port,
				smtp_timeout,
				retries,
			)
		} else {
			config.get_verif_method()
		};

		// Backward-compatibility overrides require allow_client_overrides.
		if allow_overrides {
			if let Some(yahoo_verif_method) = &self.yahoo_verif_method {
				verif_method.yahoo = yahoo_verif_method.to_yahoo_verif_method(
					effective_proxy.is_some(),
					hello_name.clone(),
					from_email.clone(),
					smtp_timeout,
					smtp_port,
					retries,
				);
			}
			if let Some(hotmailb2c_verif_method) = &self.hotmailb2c_verif_method {
				verif_method.hotmailb2c = hotmailb2c_verif_method.to_hotmailb2c_verif_method(
					effective_proxy.is_some(),
					hello_name,
					from_email,
					smtp_timeout,
					smtp_port,
					retries,
				);
			}
		}

		CheckEmailInput {
			to_email: self.to_email.clone(),
			verif_method,
			sentry_dsn: config.sentry_dsn.clone(),
			backend_name: config.backend_name.clone(),
			webdriver_config: config.webdriver.clone(),
			..Default::default()
		}
	}
}

/// The main endpoint handler that implements the logic of this route.
async fn http_handler(
	config: Arc<BackendConfig>,
	body: CheckEmailRequest,
) -> Result<impl warp::Reply, warp::Rejection> {
	// The to_email field must be present
	if body.to_email.is_empty() {
		return Err(
			ReacherResponseError::new(http::StatusCode::BAD_REQUEST, "to_email field is required.")
				.into(),
		);
	}

	let throttle_manager = config.get_throttle_manager();
	if let Some(throttle_result) = throttle_manager.check_throttle().await {
		return Err(ReacherResponseError::new(
			http::StatusCode::TOO_MANY_REQUESTS,
			format!(
				"Rate limit {} exceeded, please wait {:?}",
				throttle_result.limit_type, throttle_result.delay
			),
		)
		.into());
	}

	let out = check_email(&body.to_check_email_input(Arc::clone(&config))).await;
	throttle_manager.increment_counters().await;
	Ok(warp::reply::json(&out))
}

/// Create the `POST /check_email` endpoint.
pub fn post_check_email<'a>(
	config: Arc<BackendConfig>,
) -> impl Filter<Extract = (impl warp::Reply,), Error = warp::Rejection> + Clone + 'a {
	warp::path!("v0" / "check_email")
		.and(warp::post())
		.and(check_header(Arc::clone(&config)))
		.and(with_config(config))
		// When accepting a body, we want a JSON body (and to reject huge
		// payloads)...
		.and(warp::body::content_length_limit(1024 * 16))
		.and(warp::body::json())
		.and_then(http_handler)
		// View access logs by setting `RUST_LOG=reacher`.
		.with(warp::log(LOG_TARGET))
}

/// Warp filter that adds the BackendConfig to the handler.
pub fn with_config(
	config: Arc<BackendConfig>,
) -> impl Filter<Extract = (Arc<BackendConfig>,), Error = std::convert::Infallible> + Clone {
	warp::any().map(move || Arc::clone(&config))
}

#[cfg(test)]
mod tests {
	use super::*;
	use check_if_email_exists::smtp::verif_method::EverythingElseVerifMethod;

	#[test]
	fn client_overrides_ignored_by_default() {
		let mut cfg = BackendConfig::empty();
		cfg.from_email = "bounce-check@ovh-mx1.gosendnow.com".into();
		cfg.hello_name = "ovh-mx1.gosendnow.com".into();
		cfg.smtp_timeout = Some(12);

		let req = CheckEmailRequest {
			to_email: "alice@example.com".into(),
			from_email: Some("spoofed@victim.com".into()),
			hello_name: Some("evil.example".into()),
			smtp_port: Some(3306),
			proxy: Some(CheckEmailInputProxy {
				host: "127.0.0.1".into(),
				port: 1080,
				username: None,
				password: None,
				timeout_ms: None,
			}),
			..Default::default()
		};

		let input = req.to_check_email_input(Arc::new(cfg));
		match input.verif_method.everything_else {
			EverythingElseVerifMethod::Smtp(smtp) => {
				assert_eq!(smtp.from_email, "bounce-check@ovh-mx1.gosendnow.com");
				assert_eq!(smtp.hello_name, "ovh-mx1.gosendnow.com");
				assert_eq!(smtp.smtp_port, 25);
				assert!(smtp.proxy.is_none());
			}
			_ => panic!("expected Smtp verif_method"),
		}
	}
}
