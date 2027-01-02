//! Local sherpa-onnx v2.0.4 C adapter. The process receives prose only through its stdin.

use std::{
    ffi::{CString, OsString, c_char, c_void},
    io::{self, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    ptr,
};

pub(super) const MAX_WAV: usize = 2 * 1024 * 1024;
pub(super) const MAX_REQUEST: usize = 1_280;

// The layouts below are the C API of the pinned sherpa-onnx release. The unused
// voices stay zero initialized, as in the upstream Supertonic example.
type CStrPtr = *const c_char;

#[repr(C)]
struct Vits {
    model: CStrPtr,
    lexicon: CStrPtr,
    tokens: CStrPtr,
    data_dir: CStrPtr,
    noise_scale: f32,
    noise_scale_w: f32,
    length_scale: f32,
    dict_dir: CStrPtr,
}

#[repr(C)]
struct Matcha {
    acoustic_model: CStrPtr,
    vocoder: CStrPtr,
    lexicon: CStrPtr,
    tokens: CStrPtr,
    data_dir: CStrPtr,
    noise_scale: f32,
    length_scale: f32,
    dict_dir: CStrPtr,
}

#[repr(C)]
struct Kokoro {
    model: CStrPtr,
    voices: CStrPtr,
    tokens: CStrPtr,
    data_dir: CStrPtr,
    length_scale: f32,
    dict_dir: CStrPtr,
    lexicon: CStrPtr,
    lang: CStrPtr,
}

#[repr(C)]
struct Kitten {
    model: CStrPtr,
    voices: CStrPtr,
    tokens: CStrPtr,
    data_dir: CStrPtr,
    length_scale: f32,
    lexicon: CStrPtr,
}

#[repr(C)]
struct Zipvoice {
    tokens: CStrPtr,
    encoder: CStrPtr,
    decoder: CStrPtr,
    vocoder: CStrPtr,
    data_dir: CStrPtr,
    lexicon: CStrPtr,
    feat_scale: f32,
    t_shift: f32,
    target_rms: f32,
    guidance_scale: f32,
}

#[repr(C)]
struct Pocket {
    lm_flow: CStrPtr,
    lm_main: CStrPtr,
    encoder: CStrPtr,
    decoder: CStrPtr,
    text_conditioner: CStrPtr,
    vocab_json: CStrPtr,
    token_scores_json: CStrPtr,
    voice_embedding_cache_capacity: i32,
}

#[repr(C)]
struct Supertonic {
    duration_predictor: CStrPtr,
    text_encoder: CStrPtr,
    vector_estimator: CStrPtr,
    vocoder: CStrPtr,
    tts_json: CStrPtr,
    unicode_indexer: CStrPtr,
    voice_style: CStrPtr,
}

#[repr(C)]
struct Model {
    vits: Vits,
    num_threads: i32,
    debug: i32,
    provider: CStrPtr,
    matcha: Matcha,
    kokoro: Kokoro,
    kitten: Kitten,
    zipvoice: Zipvoice,
    pocket: Pocket,
    supertonic: Supertonic,
}

#[repr(C)]
struct Config {
    model: Model,
    rule_fsts: CStrPtr,
    max_num_sentences: i32,
    rule_fars: CStrPtr,
    silence_scale: f32,
}

#[repr(C)]
struct Generation {
    silence_scale: f32,
    speed: f32,
    sid: i32,
    reference_audio: *const f32,
    reference_audio_len: i32,
    reference_sample_rate: i32,
    reference_text: CStrPtr,
    num_steps: i32,
    extra: CStrPtr,
    phoneme_codepoints: *const i32,
    phoneme_codepoints_lens: *const i32,
    phoneme_codepoints_num_sentences: i32,
    tokens: *const CStrPtr,
    tokens_lens: *const i32,
    tokens_num_sentences: i32,
}

#[repr(C)]
struct Audio {
    samples: *const f32,
    count: i32,
    rate: i32,
}

type Destroy = unsafe extern "C" fn(*const c_void);
type FreeAudio = unsafe extern "C" fn(*const Audio);
type Callback = unsafe extern "C" fn(*const f32, i32, f32, *mut c_void) -> i32;
type Generate = unsafe extern "C" fn(
    *const c_void,
    CStrPtr,
    *const Generation,
    Option<Callback>,
    *mut c_void,
) -> *const Audio;

struct Engine {
    _library: ade_platform::NativeLibrary,
    tts: *const c_void,
    destroy: Destroy,
    generate: Generate,
    free_audio: FreeAudio,
}

pub(super) const MODEL_FILES: [&str; 7] = [
    "duration_predictor.int8.onnx",
    "text_encoder.int8.onnx",
    "vector_estimator.int8.onnx",
    "vocoder.int8.onnx",
    "tts.json",
    "unicode_indexer.bin",
    "voice.bin",
];

impl Engine {
    fn open(library: &Path) -> Option<Self> {
        // The working directory is the verified model folder. Relative ASCII
        // names also work when that folder's Windows path cannot fit a C string.
        let paths = MODEL_FILES.map(|name| CString::new(name).expect("literal filename"));
        // SAFETY: all fields are raw pointers, floats and integers. All admit zero.
        let mut config: Config = unsafe { std::mem::zeroed() };
        config.model.provider = c"cpu".as_ptr();
        config.model.num_threads = std::thread::available_parallelism().map_or(1, |cores| {
            i32::try_from(cores.get().min(4)).expect("bounded core count")
        });
        config.max_num_sentences = 1;
        config.silence_scale = 0.2;
        config.model.supertonic = Supertonic {
            duration_predictor: paths[0].as_ptr(),
            text_encoder: paths[1].as_ptr(),
            vector_estimator: paths[2].as_ptr(),
            vocoder: paths[3].as_ptr(),
            tts_json: paths[4].as_ptr(),
            unicode_indexer: paths[5].as_ptr(),
            voice_style: paths[6].as_ptr(),
        };
        // SAFETY: the parent passes a verified library from the pinned package.
        // The symbols and struct layouts match that package's header. The
        // library is retained until after its instance has been destroyed.
        unsafe {
            let library = ade_platform::load_native_library(library).ok()?;
            let make = library
                .get::<unsafe extern "C" fn(*const Config) -> *const c_void>(
                    b"SherpaOnnxCreateOfflineTts\0",
                )
                .ok()?;
            let destroy = *library
                .get::<Destroy>(b"SherpaOnnxDestroyOfflineTts\0")
                .ok()?;
            let generate = *library
                .get::<Generate>(b"SherpaOnnxOfflineTtsGenerateWithConfig\0")
                .ok()?;
            let free_audio = *library
                .get::<FreeAudio>(b"SherpaOnnxDestroyOfflineTtsGeneratedAudio\0")
                .ok()?;
            let tts = make(&config);
            if tts.is_null() {
                return None;
            }
            Some(Self {
                _library: library,
                tts,
                destroy,
                generate,
                free_audio,
            })
        }
    }

    fn render(&self, language: u8, input: Vec<u8>) -> Option<Vec<u8>> {
        let extra = match language {
            0 => c"{\"lang\":\"en\"}",
            1 => c"{\"lang\":\"ru\"}",
            _ => return None,
        };
        let text = CString::new(input).ok()?;
        let config = Generation {
            silence_scale: 0.2,
            speed: 1.0,
            sid: 5,
            reference_audio: ptr::null(),
            reference_audio_len: 0,
            reference_sample_rate: 0,
            reference_text: ptr::null(),
            num_steps: 8,
            extra: extra.as_ptr(),
            phoneme_codepoints: ptr::null(),
            phoneme_codepoints_lens: ptr::null(),
            phoneme_codepoints_num_sentences: 0,
            tokens: ptr::null(),
            tokens_lens: ptr::null(),
            tokens_num_sentences: 0,
        };
        // SAFETY: the handle is live, the strings and config stay live for the
        // call, and no callback is registered. The returned audio is freed once.
        unsafe {
            let audio = (self.generate)(self.tts, text.as_ptr(), &config, None, ptr::null_mut());
            let output = audio.as_ref()?;
            let rendered = wav(output);
            (self.free_audio)(audio);
            rendered
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: this instance owns the non-null handle and still holds the library.
        unsafe { (self.destroy)(self.tts) };
    }
}

unsafe fn wav(audio: &Audio) -> Option<Vec<u8>> {
    let count = usize::try_from(audio.count).ok()?;
    let rate = u32::try_from(audio.rate).ok()?;
    if count == 0
        || count > (MAX_WAV - 44) / 2
        || !(8_000..=96_000).contains(&rate)
        || audio.samples.is_null()
    {
        return None;
    }
    // SAFETY: sherpa's Audio owns count samples, and caller holds it until this returns.
    let samples = unsafe { std::slice::from_raw_parts(audio.samples, count) };
    let bytes = u32::try_from(count * 2).ok()?;
    let mut data = Vec::with_capacity(44 + bytes as usize);
    data.extend(b"RIFF");
    data.extend((36 + bytes).to_le_bytes());
    data.extend(b"WAVEfmt ");
    data.extend(16_u32.to_le_bytes());
    data.extend(1_u16.to_le_bytes());
    data.extend(1_u16.to_le_bytes());
    data.extend(rate.to_le_bytes());
    data.extend((rate * 2).to_le_bytes());
    data.extend(2_u16.to_le_bytes());
    data.extend(16_u16.to_le_bytes());
    data.extend(b"data");
    data.extend(bytes.to_le_bytes());
    for &sample in samples {
        data.extend(((sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16).to_le_bytes());
    }
    Some(data)
}

fn serve(engine: &Engine, mut input: impl Read, mut output: impl Write) -> io::Result<()> {
    let mut language = [0];
    while input.read(&mut language)? != 0 {
        let mut length = [0; 2];
        input.read_exact(&mut length)?;
        let length = usize::from(u16::from_be_bytes(length));
        if length == 0 || length > MAX_REQUEST {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut text = vec![0; length];
        input.read_exact(&mut text)?;
        let audio = engine.render(language[0], text).unwrap_or_default();
        output.write_all(&(audio.len() as u32).to_be_bytes())?;
        output.write_all(&audio)?;
        output.flush()?;
    }
    Ok(())
}

pub(crate) fn main(mut args: impl Iterator<Item = OsString>) -> ExitCode {
    let Some(library) = args
        .next()
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    else {
        return ExitCode::FAILURE;
    };
    if args.next().is_some() {
        return ExitCode::FAILURE;
    }
    let Some(engine) = Engine::open(&library) else {
        return ExitCode::FAILURE;
    };
    // The helper exits on EOF. There is no logger, download client or account service.
    match serve(
        &engine,
        BufReader::new(io::stdin().lock()),
        BufWriter::new(io::stdout().lock()),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}
