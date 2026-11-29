use crate::settings::save_json;
use chime::Chime;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::PathBuf,
    sync::{
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
        Mutex,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};

mod chime;

const MAX_DURATION_SECONDS: u32 = 99 * 3600 + 59 * 60 + 59;
const CHANGED: &str = "countdown-timer-changed";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    tag = "phase",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
enum Phase {
    Ready,
    Running { ends_at_ms: u64 },
    Paused { remaining_ms: u64 },
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CountdownTimer {
    title: String,
    duration_seconds: u32,
    #[serde(default)]
    chime: Chime,
    revision: u64,
    #[serde(flatten)]
    phase: Phase,
}

impl Default for CountdownTimer {
    fn default() -> Self {
        Self {
            title: "Timer".into(),
            duration_seconds: 5 * 60,
            chime: Chime::default(),
            revision: 0,
            phase: Phase::Ready,
        }
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub(crate) enum CountdownAction {
    Configure {
        title: String,
        duration_seconds: u32,
        #[serde(default)]
        chime: Option<Chime>,
    },
    Start,
    Pause,
    Reset,
}

impl CountdownTimer {
    fn apply(&mut self, action: CountdownAction, now: u64) -> Result<(), String> {
        match action {
            CountdownAction::Configure {
                title,
                duration_seconds,
                chime,
            } => {
                let title = title.trim();
                if title.is_empty() || title.chars().count() > 64 {
                    return Err("Enter a timer title between 1 and 64 characters.".into());
                }
                if !(1..=MAX_DURATION_SECONDS).contains(&duration_seconds) {
                    return Err(
                        "Enter a duration from 1 second to 99 hours, 59 minutes, 59 seconds."
                            .into(),
                    );
                }
                self.title = title.into();
                if let Some(chime) = chime {
                    self.chime = chime;
                }
                if duration_seconds != self.duration_seconds {
                    self.duration_seconds = duration_seconds;
                    self.phase = Phase::Ready;
                }
            }
            CountdownAction::Start => {
                let remaining_ms = match self.phase {
                    Phase::Running { ends_at_ms } if ends_at_ms > now => return Ok(()),
                    Phase::Paused { remaining_ms } => remaining_ms,
                    _ => u64::from(self.duration_seconds) * 1000,
                };
                self.phase = Phase::Running {
                    ends_at_ms: now + remaining_ms,
                };
            }
            CountdownAction::Pause => {
                if let Phase::Running { ends_at_ms } = self.phase {
                    if ends_at_ms > now {
                        self.phase = Phase::Paused {
                            remaining_ms: ends_at_ms - now,
                        };
                    }
                }
            }
            CountdownAction::Reset => self.phase = Phase::Ready,
        }
        Ok(())
    }

    fn alarm(&self) -> Option<Alarm> {
        match self.phase {
            Phase::Running { ends_at_ms } => Some(Alarm {
                ends_at_ms,
                chime: self.chime,
            }),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Alarm {
    ends_at_ms: u64,
    chime: Chime,
}

struct AlarmUpdate {
    at_ms: u64,
    next: Option<Alarm>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn run_alarms(updates: Receiver<AlarmUpdate>, mut alarm: Option<Alarm>, play: impl Fn(Chime)) {
    let mut played = None;
    loop {
        if let Some(next) = alarm.filter(|next| Some(next.ends_at_ms) != played) {
            // Recheck the absolute deadline after sleep or a clock change.
            let wait = next.ends_at_ms.saturating_sub(now_ms()).min(1000);
            match updates.recv_timeout(Duration::from_millis(wait)) {
                Ok(update) => {
                    alarm = update.next;
                    if update.at_ms >= next.ends_at_ms {
                        played = Some(next.ends_at_ms);
                        play(next.chime);
                    }
                }
                Err(RecvTimeoutError::Timeout) if now_ms() >= next.ends_at_ms => {
                    played = Some(next.ends_at_ms);
                    alarm = None;
                    play(next.chime);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else if let Ok(update) = updates.recv() {
            alarm = update.next;
        } else {
            return;
        }
    }
}

pub(crate) struct CountdownStore {
    path: PathBuf,
    access: Mutex<()>,
    alarms: Sender<AlarmUpdate>,
}

impl CountdownStore {
    pub(crate) fn new(config_directory: PathBuf) -> io::Result<Self> {
        let (alarms, updates) = mpsc::channel();
        let store = Self {
            path: config_directory
                .join("widget-content")
                .join("countdown-timer.json"),
            access: Mutex::new(()),
            alarms,
        };
        let upcoming = store
            .load()
            .ok()
            .and_then(|timer| timer.alarm())
            .filter(|alarm| alarm.ends_at_ms > now_ms());
        std::thread::Builder::new()
            .name("countdown-chime".into())
            .spawn(move || {
                run_alarms(updates, upcoming, |chime| {
                    if let Err(error) = chime.play() {
                        eprintln!("{error}");
                    }
                });
            })?;
        Ok(store)
    }

    fn load(&self) -> Result<CountdownTimer, String> {
        match fs::read(&self.path) {
            Ok(data) => serde_json::from_slice(&data)
                .map_err(|error| format!("Couldn’t read the timer. {error}")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(CountdownTimer::default()),
            Err(error) => Err(format!("Couldn’t read the timer. {error}")),
        }
    }
}

async fn update(
    app: AppHandle,
    source: WebviewWindow,
    action: Option<CountdownAction>,
) -> Result<CountdownTimer, String> {
    if !matches!(source.label(), "dock" | "folder" | "system") {
        return Err("The countdown timer is unavailable here.".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let store = app.state::<CountdownStore>();
        let _access = store.access.lock().map_err(|error| error.to_string())?;
        let current = store.load()?;
        let Some(action) = action else {
            return Ok(current);
        };
        let mut next = current.clone();
        let now = now_ms();
        next.apply(action, now)?;
        if next != current {
            next.revision += 1;
            save_json(&store.path, &next)?;
            if next.alarm() != current.alarm() {
                let upcoming = next.alarm().filter(|alarm| alarm.ends_at_ms > now);
                let _ = store.alarms.send(AlarmUpdate {
                    at_ms: now,
                    next: upcoming,
                });
            }
            for surface in ["dock", "folder", "system"] {
                let _ = app.emit_to(surface, CHANGED, &next);
            }
        }
        Ok(next)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) async fn read_countdown_timer(
    app: AppHandle,
    source: WebviewWindow,
) -> Result<CountdownTimer, String> {
    update(app, source, None).await
}

#[tauri::command]
pub(crate) async fn edit_countdown_timer(
    app: AppHandle,
    source: WebviewWindow,
    action: CountdownAction,
) -> Result<CountdownTimer, String> {
    update(app, source, Some(action)).await
}

#[tauri::command]
pub(crate) async fn preview_countdown_chime(
    source: WebviewWindow,
    chime: Chime,
) -> Result<(), String> {
    if source.label() != "system" {
        return Err("Open the timer settings to preview a chime.".into());
    }
    tauri::async_runtime::spawn_blocking(move || chime.play())
        .await
        .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_timers_default_to_bell() {
        let timer: CountdownTimer = serde_json::from_str(
            r#"{"title":"Espresso","durationSeconds":30,"revision":7,"phase":"ready"}"#,
        )
        .unwrap();
        assert_eq!(timer.chime, Chime::Bell);
    }

    #[test]
    fn chime_worker_cancels_pending_alarms_and_rings_each_deadline_once() {
        let (send, receive) = mpsc::channel();
        let (played, sounds) = mpsc::channel();
        let now = now_ms();
        let future = Alarm {
            ends_at_ms: now + 60_000,
            chime: Chime::Bell,
        };
        let worker = std::thread::spawn(move || {
            run_alarms(receive, Some(future), |chime| played.send(chime).unwrap());
        });
        send.send(AlarmUpdate {
            at_ms: now,
            next: None,
        })
        .unwrap();
        let due = Alarm {
            ends_at_ms: now - 1,
            chime: Chime::Pulse,
        };
        send.send(AlarmUpdate {
            at_ms: now,
            next: Some(due),
        })
        .unwrap();
        assert_eq!(
            sounds.recv_timeout(Duration::from_secs(2)).unwrap(),
            Chime::Pulse
        );
        send.send(AlarmUpdate {
            at_ms: now,
            next: Some(Alarm {
                chime: Chime::Bell,
                ..due
            }),
        })
        .unwrap();
        send.send(AlarmUpdate {
            at_ms: now,
            next: Some(Alarm {
                ends_at_ms: now - 2,
                chime: Chime::Rise,
            }),
        })
        .unwrap();
        assert_eq!(
            sounds.recv_timeout(Duration::from_secs(2)).unwrap(),
            Chime::Rise
        );
        drop(send);
        worker.join().unwrap();
        assert!(sounds.try_recv().is_err());
    }

    #[test]
    fn countdown_resumes_paused_time_and_restarts_after_expiry() {
        let mut timer = CountdownTimer::default();
        timer.apply(CountdownAction::Start, 5_000).unwrap();
        timer.apply(CountdownAction::Start, 6_000).unwrap();
        assert_eq!(
            timer.phase,
            Phase::Running {
                ends_at_ms: 305_000
            }
        );
        timer.apply(CountdownAction::Pause, 127_500).unwrap();
        assert_eq!(
            timer.phase,
            Phase::Paused {
                remaining_ms: 177_500
            }
        );

        timer.apply(CountdownAction::Start, 180_000).unwrap();
        assert_eq!(
            timer.phase,
            Phase::Running {
                ends_at_ms: 357_500
            }
        );
        timer.apply(CountdownAction::Pause, 358_000).unwrap();
        assert_eq!(
            timer.phase,
            Phase::Running {
                ends_at_ms: 357_500
            }
        );
        timer.apply(CountdownAction::Start, 358_000).unwrap();
        assert_eq!(
            timer.phase,
            Phase::Running {
                ends_at_ms: 658_000
            }
        );
        timer.apply(CountdownAction::Reset, 359_000).unwrap();
        assert_eq!(timer.phase, Phase::Ready);
    }

    #[test]
    fn countdown_saves_its_deadline_and_resets_when_duration_changes() {
        let directory = tempfile::tempdir().unwrap();
        let store = CountdownStore::new(directory.path().to_owned()).unwrap();
        let mut timer = store.load().unwrap();
        timer
            .apply(
                CountdownAction::Configure {
                    title: " Espresso ".into(),
                    duration_seconds: 30,
                    chime: Some(Chime::Marimba),
                },
                0,
            )
            .unwrap();
        timer.apply(CountdownAction::Start, 1_000).unwrap();
        save_json(&store.path, &timer).unwrap();

        let mut restored = store.load().unwrap();
        assert_eq!(restored.title, "Espresso");
        assert_eq!(restored.chime, Chime::Marimba);
        assert_eq!(restored.phase, Phase::Running { ends_at_ms: 31_000 });
        restored
            .apply(
                CountdownAction::Configure {
                    title: "Coffee".into(),
                    duration_seconds: 30,
                    chime: Some(Chime::Glass),
                },
                2_000,
            )
            .unwrap();
        assert_eq!(restored.phase, Phase::Running { ends_at_ms: 31_000 });
        assert_eq!(restored.chime, Chime::Glass);
        assert!(restored
            .apply(
                CountdownAction::Configure {
                    title: "Coffee".into(),
                    duration_seconds: 0,
                    chime: None,
                },
                2_000
            )
            .is_err());
        restored
            .apply(
                CountdownAction::Configure {
                    title: "Coffee".into(),
                    duration_seconds: 20,
                    chime: None,
                },
                2_000,
            )
            .unwrap();
        assert_eq!(restored.phase, Phase::Ready);
        assert_eq!(restored.duration_seconds, 20);
    }
}
