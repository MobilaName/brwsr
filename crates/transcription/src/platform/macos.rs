//! macOS audio capture backend using `ScreenCaptureKit` (system) and `cpal` (microphone).

use std::ptr::{self, NonNull};
use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use browser_domain::BrowserError;
use cpal::traits::HostTrait;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::NSObject;
use objc2::{define_class, msg_send, AnyThread, DefinedClass};
use objc2_core_audio_types::{kAudioFormatFlagIsFloat, AudioBuffer, AudioBufferList};
use objc2_core_foundation::CFRetained;
use objc2_core_media::{
    kCMSampleBufferFlag_AudioBufferList_Assure16ByteAlignment,
    CMAudioFormatDescriptionGetStreamBasicDescription, CMBlockBuffer, CMSampleBuffer,
};
use objc2_foundation::{NSArray, NSError, NSObjectProtocol};
use objc2_screen_capture_kit::{
    SCContentFilter, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamOutput,
    SCStreamOutputType,
};

use crate::capture::{AudioCaptureBackend, AudioSampleSink};
use crate::platform::{push_interleaved_f32, push_planar_f32_le_bytes, start_cpal_input_stream};
use crate::AudioSource;

const SC_SAMPLE_RATE: u32 = 48_000;
const SC_CHANNEL_COUNT: u16 = 2;
const SC_START_TIMEOUT: Duration = Duration::from_secs(5);

struct DelegateIvars {
    sink: AudioSampleSink,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "AgentBrowserSCAudioOutputDelegate"]
    #[ivars = DelegateIvars]
    struct StreamOutputDelegate;

    unsafe impl NSObjectProtocol for StreamOutputDelegate {}

    unsafe impl SCStreamOutput for StreamOutputDelegate {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        unsafe fn stream_did_output_sample_buffer_of_type(
            &self,
            _stream: &SCStream,
            sample_buffer: &CMSampleBuffer,
            output_type: SCStreamOutputType,
        ) {
            if output_type == SCStreamOutputType::Audio {
                unsafe {
                    handle_sc_audio_sample_buffer(sample_buffer, &self.ivars().sink);
                }
            }
        }
    }
);

impl StreamOutputDelegate {
    fn new(sink: AudioSampleSink) -> Retained<Self> {
        let this = Self::alloc().set_ivars(DelegateIvars { sink });
        unsafe { msg_send![super(this), init] }
    }
}

unsafe fn handle_sc_audio_sample_buffer(sample_buffer: &CMSampleBuffer, sink: &AudioSampleSink) {
    let mut sample_rate = SC_SAMPLE_RATE;
    let mut channels = SC_CHANNEL_COUNT;
    let mut is_float = true;

    if let Some(fmt_desc) = unsafe { sample_buffer.format_description() } {
        let asbd_ptr = unsafe { CMAudioFormatDescriptionGetStreamBasicDescription(&fmt_desc) };
        if !asbd_ptr.is_null() {
            let asbd = unsafe { &*asbd_ptr };
            if asbd.mSampleRate > 0.0 {
                sample_rate = asbd.mSampleRate.round() as u32;
            }
            if asbd.mChannelsPerFrame > 0 {
                channels = asbd.mChannelsPerFrame as u16;
            }
            is_float = (asbd.mFormatFlags & kAudioFormatFlagIsFloat) != 0;
        }
    }

    if !is_float {
        return;
    }

    let mut size_needed: usize = 0;
    let status = unsafe {
        sample_buffer.audio_buffer_list_with_retained_block_buffer(
            &mut size_needed,
            ptr::null_mut(),
            0,
            None,
            None,
            kCMSampleBufferFlag_AudioBufferList_Assure16ByteAlignment,
            ptr::null_mut(),
        )
    };
    if status != 0 || size_needed < std::mem::size_of::<AudioBufferList>() {
        return;
    }

    let u64_len = size_needed.div_ceil(std::mem::size_of::<u64>());
    let mut storage = vec![0_u64; u64_len];
    let abl_ptr = storage.as_mut_ptr().cast::<AudioBufferList>();
    let mut block_buf_ptr: *mut CMBlockBuffer = ptr::null_mut();

    let status = unsafe {
        sample_buffer.audio_buffer_list_with_retained_block_buffer(
            ptr::null_mut(),
            abl_ptr,
            size_needed,
            None,
            None,
            kCMSampleBufferFlag_AudioBufferList_Assure16ByteAlignment,
            &mut block_buf_ptr,
        )
    };

    let _retained_block = NonNull::new(block_buf_ptr).map(|nn| unsafe { CFRetained::from_raw(nn) });
    if status != 0 {
        return;
    }

    let abl = unsafe { &*abl_ptr };
    let count = abl.mNumberBuffers as usize;
    if count == 0 {
        return;
    }

    let buffers: &[AudioBuffer] =
        unsafe { std::slice::from_raw_parts(abl.mBuffers.as_ptr(), count) };
    let mut slices: Vec<&[u8]> = Vec::with_capacity(count);
    for buf in buffers {
        if buf.mData.is_null() || buf.mDataByteSize == 0 {
            continue;
        }
        let byte_slice = unsafe {
            std::slice::from_raw_parts(buf.mData.cast::<u8>(), buf.mDataByteSize as usize)
        };
        slices.push(byte_slice);
    }

    if slices.is_empty() {
        return;
    }

    if slices.len() > 1 {
        push_planar_f32_le_bytes(sink, AudioSource::System, &slices, sample_rate);
    } else {
        let interleaved: Vec<f32> = slices[0]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect();
        let buf_channels = buffers[0].mNumberChannels.max(1) as u16;
        let effective_channels = if buf_channels > 1 {
            buf_channels
        } else {
            channels
        };
        push_interleaved_f32(
            sink,
            AudioSource::System,
            &interleaved,
            sample_rate,
            effective_channels,
        );
    }
}

struct ScStreamOwner {
    stop_tx: mpsc::SyncSender<mpsc::SyncSender<Result<(), BrowserError>>>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl ScStreamOwner {
    fn start(sink: AudioSampleSink) -> Result<Self, BrowserError> {
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), BrowserError>>(1);
        let (stop_tx, stop_rx) =
            mpsc::sync_channel::<mpsc::SyncSender<Result<(), BrowserError>>>(1);

        let join = std::thread::Builder::new()
            .name("sc-audio-capture".to_owned())
            .spawn(move || {
                run_screencapturekit_owner(sink, ready_tx, stop_rx);
            })
            .map_err(|err| BrowserError::EngineError {
                detail: format!("failed to spawn ScreenCaptureKit thread: {err}"),
            })?;

        match ready_rx.recv_timeout(SC_START_TIMEOUT) {
            Ok(Ok(())) => Ok(Self {
                stop_tx,
                join: Some(join),
            }),
            Ok(Err(err)) => {
                let _ = join.join();
                Err(err)
            }
            Err(_) => Err(BrowserError::EngineError {
                detail: "timed out starting ScreenCaptureKit audio stream".to_owned(),
            }),
        }
    }

    fn stop(mut self) -> Result<(), BrowserError> {
        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
        let _ = self.stop_tx.send(ack_tx);
        let res = ack_rx.recv_timeout(SC_START_TIMEOUT).unwrap_or(Ok(()));
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
        res
    }
}

struct ActiveScStream {
    stream: Retained<SCStream>,
    _delegate: Retained<StreamOutputDelegate>,
    _queue: DispatchRetained<DispatchQueue>,
}

fn run_screencapturekit_owner(
    sink: AudioSampleSink,
    ready_tx: mpsc::SyncSender<Result<(), BrowserError>>,
    stop_rx: mpsc::Receiver<mpsc::SyncSender<Result<(), BrowserError>>>,
) {
    match start_sc_stream(sink) {
        Ok(active) => {
            let _ = ready_tx.send(Ok(()));
            if let Ok(ack_tx) = stop_rx.recv() {
                let res = stop_sc_stream(&active.stream);
                let _ = ack_tx.send(res);
            } else {
                let _ = stop_sc_stream(&active.stream);
            }
        }
        Err(err) => {
            let _ = ready_tx.send(Err(err));
        }
    }
}

fn start_sc_stream(sink: AudioSampleSink) -> Result<ActiveScStream, BrowserError> {
    let (content_tx, content_rx) =
        mpsc::sync_channel::<Result<Retained<SCShareableContent>, String>>(1);

    let block = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            if !error.is_null() {
                let err_ref = unsafe { &*error };
                let _ = content_tx.send(Err(err_ref.localizedDescription().to_string()));
                return;
            }
            if let Some(nn) = NonNull::new(content) {
                let retained = unsafe { Retained::retain(nn.as_ptr()) };
                match retained {
                    Some(c) => {
                        let _ = content_tx.send(Ok(c));
                    }
                    None => {
                        let _ =
                            content_tx.send(Err("failed to retain shareable content".to_owned()));
                    }
                }
            } else {
                let _ = content_tx.send(Err("ScreenCaptureKit returned null content".to_owned()));
            }
        },
    );

    unsafe {
        SCShareableContent::getShareableContentWithCompletionHandler(&block);
    }

    let content = content_rx
        .recv_timeout(SC_START_TIMEOUT)
        .map_err(|_| BrowserError::EngineError {
            detail: "timed out querying ScreenCaptureKit shareable content".to_owned(),
        })?
        .map_err(|msg| BrowserError::EngineError {
            detail: format!("ScreenCaptureKit unavailable: {msg}"),
        })?;

    let displays = unsafe { content.displays() };
    let display = displays
        .iter()
        .next()
        .ok_or_else(|| BrowserError::EngineError {
            detail: "no display available for ScreenCaptureKit audio capture".to_owned(),
        })?;

    let empty_windows = NSArray::new();
    let filter = unsafe {
        SCContentFilter::initWithDisplay_excludingWindows(
            SCContentFilter::alloc(),
            &display,
            &empty_windows,
        )
    };

    let config = unsafe { SCStreamConfiguration::new() };
    unsafe {
        config.setWidth(2);
        config.setHeight(2);
        config.setCapturesAudio(true);
        config.setExcludesCurrentProcessAudio(false);
        config.setSampleRate(SC_SAMPLE_RATE as isize);
        config.setChannelCount(SC_CHANNEL_COUNT as isize);
    }

    let stream = unsafe {
        SCStream::initWithFilter_configuration_delegate(SCStream::alloc(), &filter, &config, None)
    };

    let delegate = StreamOutputDelegate::new(sink);
    let queue = DispatchQueue::new(
        "com.agent-browser.sc-audio",
        dispatch2::DispatchQueueAttr::SERIAL,
    );

    unsafe {
        stream.addStreamOutput_type_sampleHandlerQueue_error(
            objc2::runtime::ProtocolObject::from_ref(&*delegate),
            SCStreamOutputType::Audio,
            Some(&queue),
        )
    }
    .map_err(|err| BrowserError::EngineError {
        detail: format!("failed to attach ScreenCaptureKit audio output: {err}"),
    })?;

    let (start_tx, start_rx) = mpsc::sync_channel::<Result<(), String>>(1);
    let start_block = RcBlock::new(move |error: *mut NSError| {
        if error.is_null() {
            let _ = start_tx.send(Ok(()));
        } else {
            let err_ref = unsafe { &*error };
            let _ = start_tx.send(Err(err_ref.localizedDescription().to_string()));
        }
    });

    unsafe {
        stream.startCaptureWithCompletionHandler(Some(&start_block));
    }

    start_rx
        .recv_timeout(SC_START_TIMEOUT)
        .map_err(|_| BrowserError::EngineError {
            detail: "timed out starting ScreenCaptureKit capture".to_owned(),
        })?
        .map_err(|msg| BrowserError::EngineError {
            detail: format!("failed to start ScreenCaptureKit capture: {msg}"),
        })?;

    Ok(ActiveScStream {
        stream,
        _delegate: delegate,
        _queue: queue,
    })
}

fn stop_sc_stream(stream: &SCStream) -> Result<(), BrowserError> {
    let (stop_tx, stop_rx) = mpsc::sync_channel::<Result<(), String>>(1);
    let stop_block = RcBlock::new(move |error: *mut NSError| {
        if error.is_null() {
            let _ = stop_tx.send(Ok(()));
        } else {
            let err_ref = unsafe { &*error };
            let _ = stop_tx.send(Err(err_ref.localizedDescription().to_string()));
        }
    });

    unsafe {
        stream.stopCaptureWithCompletionHandler(Some(&stop_block));
    }

    stop_rx
        .recv_timeout(SC_START_TIMEOUT)
        .map_err(|_| BrowserError::EngineError {
            detail: "timed out stopping ScreenCaptureKit capture".to_owned(),
        })?
        .map_err(|msg| BrowserError::EngineError {
            detail: format!("failed to stop ScreenCaptureKit capture: {msg}"),
        })
}

fn start_mic_stream(sink: AudioSampleSink) -> Result<cpal::Stream, BrowserError> {
    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or_else(|| BrowserError::EngineError {
            detail: "no default microphone input device found".to_owned(),
        })?;
    start_cpal_input_stream(&device, sink, AudioSource::Microphone, "microphone")
}

/// macOS [`AudioCaptureBackend`] using `ScreenCaptureKit` for system output
/// and `cpal` for microphone input.
pub struct MacOsAudioCapture {
    sc_stream: Option<ScStreamOwner>,
    mic_stream: Option<cpal::Stream>,
}

impl std::fmt::Debug for MacOsAudioCapture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MacOsAudioCapture")
            .field("sc_active", &self.sc_stream.is_some())
            .field("mic_active", &self.mic_stream.is_some())
            .finish()
    }
}

impl Default for MacOsAudioCapture {
    fn default() -> Self {
        Self::new()
    }
}

impl MacOsAudioCapture {
    /// Creates an idle [`MacOsAudioCapture`] backend.
    pub fn new() -> Self {
        Self {
            sc_stream: None,
            mic_stream: None,
        }
    }
}

impl AudioCaptureBackend for MacOsAudioCapture {
    fn start(&mut self, source: AudioSource, sink: AudioSampleSink) -> Result<(), BrowserError> {
        if self.sc_stream.is_some() || self.mic_stream.is_some() {
            return Err(BrowserError::InvalidArgument {
                message: "audio capture is already active".to_owned(),
            });
        }

        match source {
            AudioSource::System => {
                self.sc_stream = Some(ScStreamOwner::start(sink)?);
            }
            AudioSource::Microphone => {
                self.mic_stream = Some(start_mic_stream(sink)?);
            }
            AudioSource::Both => {
                let sc = ScStreamOwner::start(sink.clone())?;
                match start_mic_stream(sink) {
                    Ok(mic) => {
                        self.sc_stream = Some(sc);
                        self.mic_stream = Some(mic);
                    }
                    Err(err) => {
                        let _ = sc.stop();
                        return Err(err);
                    }
                }
            }
        }

        Ok(())
    }

    fn stop(&mut self) -> Result<(), BrowserError> {
        self.mic_stream.take();
        if let Some(sc) = self.sc_stream.take() {
            sc.stop()?;
        }
        Ok(())
    }
}

impl Drop for MacOsAudioCapture {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
