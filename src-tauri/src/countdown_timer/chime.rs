use serde::{Deserialize, Serialize};
use std::{f32::consts::TAU, ptr::null_mut, sync::Mutex};
use windows_sys::Win32::Media::Audio::{PlaySoundA, SND_MEMORY, SND_NODEFAULT, SND_SYNC};

const SAMPLE_RATE: u32 = 22_050;
static PLAYBACK: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Chime {
    #[default]
    Bell,
    Glass,
    Marimba,
    Pulse,
    Rise,
}

impl Chime {
    pub(super) fn play(self) -> Result<(), String> {
        let wave = self.wave();
        let _playback = PLAYBACK.lock().map_err(|error| error.to_string())?;
        // Synchronous playback keeps the WAV buffer alive until WinMM is finished with it.
        let played = unsafe {
            PlaySoundA(
                wave.as_ptr(),
                null_mut(),
                SND_MEMORY | SND_NODEFAULT | SND_SYNC,
            )
        };
        if played == 0 {
            return Err("Couldn’t play the timer chime.".into());
        }
        Ok(())
    }

    fn wave(self) -> Vec<u8> {
        let (notes, decay, overtone, weight): (&[(u32, f32)], f32, f32, f32) = match self {
            Self::Bell => (&[(0, 784.0), (160, 1046.5)], 9.0, 2.01, 0.24),
            Self::Glass => (
                &[(0, 1318.5), (105, 1568.0), (210, 1975.5)],
                14.0,
                2.76,
                0.18,
            ),
            Self::Marimba => (
                &[(0, 523.25), (115, 659.25), (245, 783.99)],
                19.0,
                4.0,
                0.27,
            ),
            Self::Pulse => (&[(0, 880.0), (220, 880.0)], 23.0, 1.5, 0.1),
            Self::Rise => (
                &[(0, 587.33), (95, 739.99), (190, 880.0), (290, 1174.66)],
                11.0,
                2.0,
                0.13,
            ),
        };
        let length = notes.last().unwrap().0 + 430;
        let samples = SAMPLE_RATE * length / 1000;
        let data_size = samples * 2;
        let mut wave = Vec::with_capacity(44 + data_size as usize);
        wave.extend(b"RIFF");
        wave.extend((36 + data_size).to_le_bytes());
        wave.extend(b"WAVEfmt ");
        wave.extend(16u32.to_le_bytes());
        wave.extend(1u16.to_le_bytes()); // PCM
        wave.extend(1u16.to_le_bytes()); // Mono
        wave.extend(SAMPLE_RATE.to_le_bytes());
        wave.extend((SAMPLE_RATE * 2).to_le_bytes());
        wave.extend(2u16.to_le_bytes());
        wave.extend(16u16.to_le_bytes());
        wave.extend(b"data");
        wave.extend(data_size.to_le_bytes());
        for sample in 0..samples {
            let time = sample as f32 / SAMPLE_RATE as f32;
            let mut value = 0.0;
            for &(start, hz) in notes {
                let age = time - start as f32 / 1000.0;
                if !(0.0..0.43).contains(&age) {
                    continue;
                }
                let envelope = (age / 0.009).min(1.0) * ((0.43 - age) / 0.03).min(1.0);
                let angle = TAU * hz * age;
                value += envelope * (-decay * age).exp() * angle.sin()
                    + envelope * weight * (-decay * 2.4 * age).exp() * (angle * overtone).sin();
            }
            let pcm = (value * 6800.0).clamp(-32000.0, 32000.0).round() as i16;
            wave.extend(pcm.to_le_bytes());
        }
        wave
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chimes_generate_five_distinct_pcm_sounds() {
        let mut waves = Vec::new();
        for chime in [
            Chime::Bell,
            Chime::Glass,
            Chime::Marimba,
            Chime::Pulse,
            Chime::Rise,
        ] {
            let wave = chime.wave();
            assert_eq!(&wave[..4], b"RIFF");
            assert_eq!(&wave[36..40], b"data");
            assert_eq!(
                u32::from_le_bytes(wave[40..44].try_into().unwrap()) as usize,
                wave.len() - 44
            );
            assert!(wave[44..].iter().any(|byte| *byte != 0));
            assert!(!waves.contains(&wave));
            waves.push(wave);
        }
    }
}
