use crate::widget_content::require_panel;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tauri::{Url, WebviewWindow};

const MAX_FEED_BYTES: usize = 4 * 1024 * 1024;

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct CalendarFeedSettings {
    url: String,
    visible: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum CalendarProvider {
    Outlook,
    Google,
}

impl CalendarFeedSettings {
    pub(crate) fn valid_for(&self, provider: CalendarProvider) -> bool {
        if self.url.is_empty() {
            !self.visible
        } else {
            provider.feed_address(&self.url).is_some()
        }
    }
}

impl CalendarProvider {
    fn name(self) -> &'static str {
        match self {
            Self::Outlook => "Outlook",
            Self::Google => "Google Calendar",
        }
    }

    pub(crate) fn invalid_link(self) -> &'static str {
        match self {
            Self::Outlook => "Enter the published ICS link from Outlook.",
            Self::Google => {
                "Enter the iCal link from Google Calendar’s Integrate calendar settings."
            }
        }
    }

    fn permits_url(self, url: &Url) -> bool {
        if url.scheme() != "https"
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
        {
            return false;
        }
        match self {
            Self::Outlook => matches!(
                url.host_str(),
                Some(
                    "outlook.office365.com"
                        | "outlook.office.com"
                        | "outlook.live.com"
                        | "outlook.cloud.microsoft"
                        | "outlook.office365.us"
                )
            ),
            Self::Google => {
                matches!(
                    url.host_str(),
                    Some("calendar.google.com" | "www.google.com")
                ) && url.path().starts_with("/calendar/ical/")
            }
        }
    }

    fn feed_address(self, input: &str) -> Option<Url> {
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
        (self.permits_url(&url) && url.path().to_ascii_lowercase().ends_with(".ics")).then_some(url)
    }
}

#[tauri::command]
pub(crate) async fn fetch_outlook_calendar(
    source: WebviewWindow,
    address: String,
) -> Result<String, String> {
    fetch_calendar(source, address, CalendarProvider::Outlook).await
}

#[tauri::command]
pub(crate) async fn fetch_google_calendar(
    source: WebviewWindow,
    address: String,
) -> Result<String, String> {
    fetch_calendar(source, address, CalendarProvider::Google).await
}

async fn fetch_calendar(
    source: WebviewWindow,
    address: String,
    provider: CalendarProvider,
) -> Result<String, String> {
    require_panel(&source)?;
    let url = provider
        .feed_address(&address)
        .ok_or(provider.invalid_link())?;
    let name = provider.name();
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    let client = reqwest::Client::builder()
        .https_only(true)
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if provider.permits_url(attempt.url()) && attempt.previous().len() < 4 {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .map_err(|_| format!("Couldn’t start the connection to {name}."))?;

    // Avoid returning errors that contain the private publishing URL.
    let mut response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "text/calendar, */*;q=0.5")
        .send()
        .await
        .map_err(|_| format!("Couldn’t reach {name}. Try again."))?;
    if !response.status().is_success() {
        return Err(format!(
            "{name} couldn’t open this calendar. Check the calendar link."
        ));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| format!("Couldn’t read the calendar from {name}."))?
    {
        if body.len() + chunk.len() > MAX_FEED_BYTES {
            return Err(format!("This calendar from {name} is too large to load."));
        }
        body.extend_from_slice(&chunk);
    }
    let text =
        String::from_utf8(body).map_err(|_| format!("{name} returned an unreadable calendar."))?;
    let text = text.trim_start_matches('\u{feff}').trim();
    if !text.starts_with("BEGIN:VCALENDAR") || !text.ends_with("END:VCALENDAR") {
        return Err(provider.invalid_link().into());
    }
    Ok(text.into())
}

#[test]
fn accepts_outlook_publication_urls_and_limits_redirect_hosts() {
    let provider = CalendarProvider::Outlook;
    let feed = "webcal://outlook.office365.com/owa/calendar/example/token/calendar.ics";
    assert_eq!(provider.feed_address(feed).unwrap().scheme(), "https");
    for address in [
        "https://outlook.live.com/owa/calendar/example/calendar.html",
        "http://outlook.live.com/owa/calendar/example/calendar.ics",
        "https://outlook.live.com.example.org/calendar.ics",
        "https://someone@outlook.live.com/calendar.ics",
        "https://outlook.office.com:444/calendar.ics",
    ] {
        assert!(provider.feed_address(address).is_none());
    }
    assert!(!provider.permits_url(&Url::parse("https://login.microsoftonline.com/common").unwrap()));
}

#[test]
fn google_links_and_redirects_stay_on_google_calendar_feed_routes() {
    let provider = CalendarProvider::Google;
    let feed = "webcal://calendar.google.com/calendar/ical/example%40example.org/private-example/basic.ics";
    assert_eq!(provider.feed_address(feed).unwrap().scheme(), "https");
    assert!(provider
        .feed_address("https://www.google.com/calendar/ical/example/public/basic.ics")
        .is_some());
    assert!(CalendarProvider::Outlook.feed_address(feed).is_none());
    for address in [
        "http://calendar.google.com/calendar/ical/example/basic.ics",
        "https://calendar.google.com.example.org/calendar/ical/example/basic.ics",
        "https://someone@calendar.google.com/calendar/ical/example/basic.ics",
        "https://calendar.google.com:444/calendar/ical/example/basic.ics",
        "https://calendar.google.com/calendar/embed?src=example",
        "https://calendar.google.com/calendar/ical/../other.ics",
        "https://www.google.com/url?q=https://example.org/basic.ics",
        "https://outlook.office.com/owa/calendar/example/calendar.ics",
    ] {
        let url = Url::parse(address).unwrap();
        assert!(!provider.permits_url(&url));
        assert!(provider.feed_address(address).is_none());
    }
}
