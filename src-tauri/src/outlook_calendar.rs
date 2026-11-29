use crate::widget_content::require_panel;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tauri::{Url, WebviewWindow};

const MAX_FEED_BYTES: usize = 4 * 1024 * 1024;

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct OutlookCalendarSettings {
    url: String,
    visible: bool,
}

impl OutlookCalendarSettings {
    pub(crate) fn valid(&self) -> bool {
        if self.url.is_empty() {
            !self.visible
        } else {
            feed_address(&self.url).is_some()
        }
    }
}

fn outlook_host(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(
            url.host_str(),
            Some(
                "outlook.office365.com"
                    | "outlook.office.com"
                    | "outlook.live.com"
                    | "outlook.cloud.microsoft"
                    | "outlook.office365.us"
            )
        )
}

fn feed_address(input: &str) -> Option<Url> {
    let input = input.trim();
    if input.len() > 4096 {
        return None;
    }
    let url = if let Some(path) = input.strip_prefix("webcal://") {
        Url::parse(&format!("https://{path}"))
    } else {
        Url::parse(input)
    }
    .ok()?;
    (outlook_host(&url)
        && url.fragment().is_none()
        && url.path().to_ascii_lowercase().ends_with(".ics"))
    .then_some(url)
}

#[tauri::command]
pub(crate) async fn fetch_outlook_calendar(
    source: WebviewWindow,
    address: String,
) -> Result<String, String> {
    require_panel(&source)?;
    let url = feed_address(&address).ok_or("Enter the published ICS link from Outlook.")?;
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    let client = reqwest::Client::builder()
        .https_only(true)
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if outlook_host(attempt.url()) && attempt.previous().len() < 4 {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .map_err(|_| "Couldn’t start the Outlook connection.")?;

    // Avoid returning errors that contain the private publishing URL.
    let mut response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "text/calendar, */*;q=0.5")
        .send()
        .await
        .map_err(|_| "Couldn’t reach Outlook. Try again.")?;
    if !response.status().is_success() {
        return Err(
            "Outlook couldn’t open this calendar. Check the publishing link in Outlook.".into(),
        );
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Couldn’t read the Outlook calendar.")?
    {
        if body.len() + chunk.len() > MAX_FEED_BYTES {
            return Err("This Outlook calendar is too large to load.".into());
        }
        body.extend_from_slice(&chunk);
    }
    let text = String::from_utf8(body).map_err(|_| "Outlook returned an unreadable calendar.")?;
    let text = text.trim_start_matches('\u{feff}').trim();
    if !text.starts_with("BEGIN:VCALENDAR") || !text.ends_with("END:VCALENDAR") {
        return Err(
            "This link didn’t return an Outlook calendar. Copy the ICS link in Outlook.".into(),
        );
    }
    Ok(text.into())
}

#[test]
fn accepts_outlook_publication_urls_and_limits_redirect_hosts() {
    let feed = "webcal://outlook.office365.com/owa/calendar/example/token/calendar.ics";
    assert_eq!(feed_address(feed).unwrap().scheme(), "https");
    for address in [
        "https://outlook.live.com/owa/calendar/example/calendar.html",
        "http://outlook.live.com/owa/calendar/example/calendar.ics",
        "https://outlook.live.com.example.org/calendar.ics",
        "https://someone@outlook.live.com/calendar.ics",
        "https://outlook.office.com:444/calendar.ics",
    ] {
        assert!(feed_address(address).is_none());
    }
    assert!(!outlook_host(
        &Url::parse("https://login.microsoftonline.com/common").unwrap()
    ));
}
