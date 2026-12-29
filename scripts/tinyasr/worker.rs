//! Offline QA helper. stdin is framed mono PCM16LE. No network or audio files.
#![forbid(unsafe_code)]
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use sha2::{Digest, Sha256};
use std::{
    io::{self, Read, Write},
    path::Path,
};
use tinyasr::{Event, Files, Models, Session};

fn model(root: &Path, name: &str, hash: &str) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    std::fs::File::open(root.join(name))?
        .take(40_000_000)
        .read_to_end(&mut data)?;
    if format!("{:x}", Sha256::digest(&data)) != hash {
        return Err(io::Error::other("Unexpected speech model"));
    }
    Ok(data)
}

fn collect(events: Vec<Event>, text: &mut String) -> bool {
    let mut heard = false;
    for event in events {
        let words = match event {
            Event::Commit(words) => words,
            Event::Replace(words) => {
                text.clear();
                words
            }
            Event::Partial { open, tail } => {
                heard |= !open.is_empty() || !tail.is_empty();
                continue;
            }
            Event::Eou { .. } => continue,
        };
        for w in words {
            if !w.join && !text.is_empty() {
                text.push(' ');
            }
            text.push_str(&w.text);
            heard = true;
        }
    }
    heard
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::current_exe()?
        .parent()
        .ok_or("missing directory")?
        .to_owned();
    let mut models = Models::load(Files {
        asr: &model(
            &root,
            "en-ru-uk.tzf",
            "78ab8bfdf294829dcc804ec9403283bb9ce4e69483ea59812c49ea5934b7ee69",
        )?,
        vad: &model(
            &root,
            "silero_vad.onnx",
            "f6f4407b41e05e277e7f5cfd9b9ae957b1dfe763c6076a934734c0b448e09b31",
        )?,
    })?;
    models.set_threads(4);
    let mut input = io::stdin().lock();
    let mut out = io::stdout().lock();
    out.write_all(b"TAS1")?;
    out.flush()?;
    loop {
        let mut header = [0; 4];
        if input.read_exact(&mut header).is_err() {
            return Ok(());
        }
        let rate = u32::from_le_bytes(header);
        if !(8000..=192000).contains(&rate) {
            return Err("bad rate".into());
        }
        let mut session = Session::new(&models, "en", Default::default())?;
        let mut text = String::new();
        let mut total = 0usize;
        let mut converter = if rate == 16000 {
            None
        } else {
            Some(SincFixedIn::<f32>::new(
                16000. / f64::from(rate),
                1.,
                SincInterpolationParameters {
                    sinc_len: 128,
                    f_cutoff: 0.95,
                    interpolation: SincInterpolationType::Linear,
                    oversampling_factor: 128,
                    window: WindowFunction::BlackmanHarris2,
                },
                rate as usize / 10,
                1,
            )?)
        };
        let mut pending = Vec::new();
        loop {
            input.read_exact(&mut header)?;
            let n = u32::from_le_bytes(header) as usize;
            if n > 192000 || total + n > rate as usize * 65 {
                return Err("bad frame".into());
            }
            total += n;
            let mut bytes = vec![0; n * 2];
            input.read_exact(&mut bytes)?;
            pending.extend(
                bytes
                    .chunks_exact(2)
                    .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.),
            );
            let mut heard = false;
            if let Some(resampler) = &mut converter {
                let chunk = resampler.input_frames_next();
                if n == 0 {
                    pending.resize(pending.len() + 128, 0.);
                }
                while pending.len() >= chunk || (n == 0 && !pending.is_empty()) {
                    let take = chunk.min(pending.len());
                    let mut frame: Vec<_> = pending.drain(..take).collect();
                    frame.resize(chunk, 0.);
                    let audio = resampler.process(&[frame], None)?;
                    let valid = audio[0].len() * take / chunk;
                    heard |= collect(session.push(&audio[0][..valid]), &mut text);
                }
            } else if n > 0 {
                heard = collect(session.push(&pending), &mut text);
                pending.clear();
            }
            if n == 0 {
                collect(session.finish(), &mut text);
                out.write_all(&(text.len() as u32).to_le_bytes())?;
                out.write_all(text.as_bytes())?;
                out.flush()?;
                break;
            }
            out.write_all(&[u8::from(heard)])?;
            out.flush()?;
        }
    }
}
