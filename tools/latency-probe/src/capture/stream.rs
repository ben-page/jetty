//! The `PipeWire` thread: receives the screencast stream and forwards frames.
//!
//! All `PipeWire` objects are `!Send`, so they are created, used and dropped
//! on this one thread. It talks to the rest of the crate only through
//! channels: frames out ([`LatestSender`]), the negotiated format out once
//! (`ready`), and a quit signal in (a `pipewire::channel`).

use std::os::fd::OwnedFd;
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use pipewire as pw;
use pw::properties::properties;
use pw::spa;
use pw::spa::buffer::DataType;
use pw::spa::param::ParamType;
use pw::spa::param::format::{FormatProperties, MediaSubtype, MediaType};
use pw::spa::param::video::{VideoFormat, VideoInfoRaw};
use pw::spa::pod::{Pod, Value, serialize::PodSerializer};
use pw::stream::{StreamBox, StreamFlags, StreamState};

use super::queue::LatestSender;
use crate::frame::Frame;
use crate::probe::ProbeError;

/// Pixel formats we accept: all 4 bytes per pixel. Diffing compares bytes
/// only, so channel order doesn't matter.
const FORMATS: [VideoFormat; 4] = [
    VideoFormat::BGRx,
    VideoFormat::BGRA,
    VideoFormat::RGBx,
    VideoFormat::RGBA,
];

/// Message for a compositor that offers no CPU-mappable buffers.
pub(super) const DMABUF_ONLY: &str =
    "compositor offered only DMA-BUF frames; shared-memory capture unavailable";

/// What the format negotiation settled, sent once on `ready`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Negotiated {
    /// Frame size in pixels.
    pub size: (u32, u32),
    /// The frame rate the compositor paces the stream by, if it said
    /// ([`negotiated_rate_hz`]).
    pub rate_hz: Option<f64>,
}

/// Everything the thread needs; all of it is `Send`.
pub(super) struct StreamArgs {
    /// The `PipeWire` remote opened by the portal.
    pub fd: OwnedFd,
    /// The screencast node to connect to.
    pub node_id: u32,
    /// Where frames (and a final error) go.
    pub frames: LatestSender,
    /// Receives the negotiated format once, or the setup error.
    pub ready: Sender<Result<Negotiated, ProbeError>>,
    /// Any message on it makes the thread quit its main loop and exit.
    pub quit: pw::channel::Receiver<()>,
}

/// Runs the stream until a quit message arrives. Setup errors go to `ready`.
pub(super) fn run(args: StreamArgs) {
    let ready = args.ready.clone();
    if let Err(e) = run_loop(args) {
        let _ = ready.try_send(Err(ProbeError::Source(format!("PipeWire setup: {e}"))));
    }
}

/// Per-stream state owned by the listener callbacks.
struct State {
    frames: LatestSender,
    /// Taken when the format is first known (or setup fails).
    ready: Option<Sender<Result<Negotiated, ProbeError>>>,
    /// Negotiated frame size, once known.
    size: Option<(u32, u32)>,
    /// Set after a fatal error has been sent; nothing is sent after it.
    failed: bool,
    /// The stream has reached `Streaming` at least once.
    streamed: bool,
}

impl State {
    /// Reports a fatal error once, both to a waiting `open` and the frames.
    fn fail(&mut self, msg: String) {
        if self.failed {
            return;
        }
        self.failed = true;
        if let Some(ready) = self.ready.take() {
            let _ = ready.try_send(Err(ProbeError::Source(msg.clone())));
        }
        self.frames.send(Err(ProbeError::Source(msg)));
    }
}

fn run_loop(args: StreamArgs) -> Result<(), pw::Error> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context.connect_fd_rc(args.fd, None)?;

    let quit_loop = mainloop.downgrade();
    let _quit = args.quit.attach(mainloop.loop_(), move |()| {
        if let Some(mainloop) = quit_loop.upgrade() {
            mainloop.quit();
        }
    });

    let stream = StreamBox::new(
        &core,
        "latency-probe",
        properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )?;

    let state = State {
        frames: args.frames,
        ready: Some(args.ready),
        size: None,
        failed: false,
        streamed: false,
    };
    let _listener = stream
        .add_local_listener_with_user_data(state)
        .state_changed(|_, state, _old, new| on_state_changed(state, new))
        .param_changed(|_, state, id, param| on_param_changed(state, id, param))
        .process(on_process)
        .register()?;

    let format = enum_format_pod()?;
    let mut params = [Pod::from_bytes(&format).ok_or(pw::Error::CreationFailed)?];
    stream.connect(
        spa::utils::Direction::Input,
        Some(args.node_id),
        StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
        &mut params,
    )?;

    mainloop.run();
    Ok(())
}

fn on_state_changed(state: &mut State, new: StreamState) {
    match new {
        StreamState::Error(msg) => state.fail(format!("PipeWire stream error: {msg}")),
        StreamState::Streaming => state.streamed = true,
        StreamState::Unconnected if state.streamed => {
            state.fail("the screencast ended (PipeWire stream disconnected)".to_owned());
        }
        _ => {}
    }
}

fn on_param_changed(state: &mut State, id: u32, param: Option<&Pod>) {
    let Some(param) = param else { return };
    if id != ParamType::Format.as_raw() {
        return;
    }
    let Ok((media_type, media_subtype)) = spa::param::format_utils::parse_format(param) else {
        return;
    };
    if media_type != MediaType::Video || media_subtype != MediaSubtype::Raw {
        return;
    }
    let mut info = VideoInfoRaw::new();
    if info.parse(param).is_err() {
        return;
    }
    if !FORMATS.contains(&info.format()) {
        state.fail(format!(
            "compositor negotiated unsupported pixel format {:?}",
            info.format()
        ));
        return;
    }
    let size = info.size();
    if size.width == 0 || size.height == 0 {
        return;
    }
    state.size = Some((size.width, size.height));
    if let Some(ready) = state.ready.take() {
        let _ = ready.try_send(Ok(Negotiated {
            size: (size.width, size.height),
            rate_hz: negotiated_rate_hz(info.framerate(), info.max_framerate()),
        }));
    }
}

/// The rate the stream is paced by, in Hz: `max_framerate` if set, else a
/// fixed `framerate`; `None` if neither is a positive fraction. With a
/// variable rate (`framerate` 0/1), compositors such as `KWin` send frames on
/// damage, at most `max_framerate` per second.
pub(super) fn negotiated_rate_hz(
    framerate: spa::utils::Fraction,
    max_framerate: spa::utils::Fraction,
) -> Option<f64> {
    let hz = |f: spa::utils::Fraction| {
        (f.num > 0 && f.denom > 0).then(|| f64::from(f.num) / f64::from(f.denom))
    };
    hz(max_framerate).or_else(|| hz(framerate))
}

fn on_process(stream: &pw::stream::Stream, state: &mut State) {
    // Dropping the buffer queues it back to PipeWire.
    let Some(mut buffer) = stream.dequeue_buffer() else {
        return;
    };
    // Stamp on arrival, before any copying (see `PortalCapture` docs).
    let captured_at = Instant::now();
    if state.failed {
        return;
    }
    let Some((width, height)) = state.size else {
        return;
    };
    let Some(data) = buffer.datas_mut().first_mut() else {
        return;
    };
    let chunk = data.chunk();
    if chunk.flags().contains(spa::buffer::ChunkFlags::CORRUPTED) {
        return;
    }
    let info = ChunkInfo {
        offset: chunk.offset(),
        size: chunk.size(),
        stride: chunk.stride(),
    };
    let data_type = data.type_();
    let Some(map) = data.data() else {
        state.fail(if data_type == DataType::DmaBuf {
            DMABUF_ONLY.to_owned()
        } else {
            format!("compositor sent an unmapped {data_type:?} buffer; capture unavailable")
        });
        return;
    };
    if let Some((bytes, stride)) = frame_bytes(map, &info, width, height) {
        state.frames.send(Ok(Frame {
            width,
            height,
            stride,
            data: bytes.to_vec(),
            captured_at,
        }));
    }
}

/// The parts of a buffer's SPA chunk that locate the frame in its mapping.
#[derive(Clone, Copy, Debug)]
pub(super) struct ChunkInfo {
    /// Start of the valid data in the mapping.
    pub offset: u32,
    /// Bytes of valid data from `offset`.
    pub size: u32,
    /// Bytes per row; zero or negative means "not set".
    pub stride: i32,
}

/// The bytes of a `width` x `height` 4-bytes-per-pixel frame in `map`, and its
/// stride; `None` if the buffer can't hold a whole frame (it is skipped).
///
/// Copies at most `stride * height` bytes, bounded by the chunk size and the
/// mapping. Never panics, whatever the chunk claims.
pub(super) fn frame_bytes<'m>(
    map: &'m [u8],
    chunk: &ChunkInfo,
    width: u32,
    height: u32,
) -> Option<(&'m [u8], u32)> {
    if width == 0 || height == 0 || chunk.size == 0 {
        return None;
    }
    let row = u64::from(width) * 4;
    let stride = match u64::try_from(chunk.stride) {
        Ok(s) if s > 0 => s,
        _ => row,
    };
    if stride < row {
        return None;
    }
    let valid = map.get(usize::try_from(chunk.offset).ok()?..)?;
    let valid = valid.get(..usize::try_from(chunk.size).ok()?.min(valid.len()))?;
    let needed = u64::from(height - 1) * stride + row;
    if (valid.len() as u64) < needed {
        return None;
    }
    let take = (stride * u64::from(height)).min(valid.len() as u64);
    Some((
        valid.get(..usize::try_from(take).ok()?)?,
        u32::try_from(stride).ok()?,
    ))
}

/// Lowest frame rate offered: 0/1, which in `PipeWire` means "variable".
const FRAMERATE_FLOOR: spa::utils::Fraction = spa::utils::Fraction { num: 0, denom: 1 };
/// Highest frame rate offered; far above any monitor's refresh rate.
const FRAMERATE_CEILING: spa::utils::Fraction = spa::utils::Fraction {
    num: 1000,
    denom: 1,
};

/// Serializes the `EnumFormat` param: raw video in one of [`FORMATS`], any
/// size, variable frame rate with no cap below the monitor's refresh rate.
fn enum_format_pod() -> Result<Vec<u8>, pw::Error> {
    let obj = spa::pod::object!(
        spa::utils::SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        spa::pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        spa::pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        spa::pod::property!(
            FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            FORMATS[0],
            FORMATS[0],
            FORMATS[1],
            FORMATS[2],
            FORMATS[3],
        ),
        spa::pod::property!(
            FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            spa::utils::Rectangle {
                width: 1920,
                height: 1080
            },
            spa::utils::Rectangle {
                width: 1,
                height: 1
            },
            spa::utils::Rectangle {
                width: 16384,
                height: 16384
            }
        ),
        // Frame rate must not be capped, or every latency gains up to a
        // frame of the cap and results differ by monitor. Compositors send
        // frames on damage ("variable rate", framerate 0/1) and pace them by
        // the negotiated maxFramerate: KWin's screencaststream.cpp offers
        // framerate fixed at 0/1 and maxFramerate as a range 0..refresh with
        // the refresh rate as default, then paces by the negotiated
        // max_framerate. So: framerate defaults to 0/1 (variable), and
        // maxFramerate defaults to the top of a wide range, which
        // intersection clamps to the monitor's refresh rate. OBS
        // (linux-pipewire/pipewire.c) also uses a 0/1..360/1 framerate range.
        spa::pod::property!(
            FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            FRAMERATE_FLOOR,
            FRAMERATE_FLOOR,
            FRAMERATE_CEILING
        ),
        spa::pod::property!(
            FormatProperties::VideoMaxFramerate,
            Choice,
            Range,
            Fraction,
            FRAMERATE_CEILING,
            FRAMERATE_FLOOR,
            FRAMERATE_CEILING
        ),
    );
    PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &Value::Object(obj))
        .map(|(cursor, _)| cursor.into_inner())
        .map_err(|_| pw::Error::CreationFailed)
}

/// How long [`super::PortalCapture::open`] waits for the format negotiation.
pub(super) const READY_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(test)]
mod tests {
    use pw::spa::pod::deserialize::PodDeserializer;
    use pw::spa::pod::{ChoiceValue, Value};
    use pw::spa::utils::{Choice, ChoiceEnum, Fraction};

    use super::*;

    fn chunk(offset: u32, size: u32, stride: i32) -> ChunkInfo {
        ChunkInfo {
            offset,
            size,
            stride,
        }
    }

    #[test]
    fn copies_exactly_stride_times_height() {
        let map = vec![1u8; 100];
        let (bytes, stride) = frame_bytes(&map, &chunk(0, 100, 12), 2, 3).unwrap();
        assert_eq!((bytes.len(), stride), (36, 12));
    }

    #[test]
    fn honours_chunk_offset() {
        let mut map = vec![0u8; 40];
        map[8..40].fill(9);
        let (bytes, _) = frame_bytes(&map, &chunk(8, 32, 8), 2, 4).unwrap();
        assert_eq!(bytes, &[9u8; 32][..]);
    }

    #[test]
    fn unset_stride_means_tightly_packed() {
        let map = vec![0u8; 24];
        assert_eq!(frame_bytes(&map, &chunk(0, 24, 0), 2, 3).unwrap().1, 8);
        assert_eq!(frame_bytes(&map, &chunk(0, 24, -8), 2, 3).unwrap().1, 8);
    }

    #[test]
    fn last_row_may_omit_padding() {
        // 3 rows, stride 12, row 8: needs 2*12+8 = 32 bytes, not 36.
        let map = vec![0u8; 32];
        let (bytes, _) = frame_bytes(&map, &chunk(0, 32, 12), 2, 3).unwrap();
        assert_eq!(bytes.len(), 32);
    }

    #[test]
    fn skips_buffers_that_cannot_hold_a_frame() {
        let map = vec![0u8; 64];
        // truncated by the chunk size
        assert!(frame_bytes(&map, &chunk(0, 20, 8), 2, 3).is_none());
        // offset past the mapping
        assert!(frame_bytes(&map, &chunk(100, 8, 8), 1, 1).is_none());
        // chunk size beyond the mapping is clamped, then too short
        assert!(frame_bytes(&map, &chunk(48, 1000, 8), 2, 3).is_none());
        // stride narrower than a row
        assert!(frame_bytes(&map, &chunk(0, 64, 4), 2, 3).is_none());
        // empty chunk or empty frame
        assert!(frame_bytes(&map, &chunk(0, 0, 8), 2, 3).is_none());
        assert!(frame_bytes(&map, &chunk(0, 64, 8), 0, 3).is_none());
    }

    /// The `Choice<Fraction>` range of property `key` in the `EnumFormat` pod.
    fn fraction_range(key: FormatProperties) -> (Fraction, Fraction, Fraction) {
        let bytes = enum_format_pod().unwrap();
        let (_, value) = PodDeserializer::deserialize_any_from(&bytes).unwrap();
        let Value::Object(obj) = value else {
            panic!("not an object: {value:?}")
        };
        let prop = obj
            .properties
            .iter()
            .find(|p| p.key == key.as_raw())
            .unwrap_or_else(|| panic!("no property {key:?}"));
        match &prop.value {
            Value::Choice(ChoiceValue::Fraction(Choice(
                _,
                ChoiceEnum::Range { default, min, max },
            ))) => (*default, *min, *max),
            other => panic!("not a fraction range: {other:?}"),
        }
    }

    fn fraction(num: u32, denom: u32) -> Fraction {
        Fraction { num, denom }
    }

    #[test]
    fn framerate_is_variable_and_uncapped() {
        assert_eq!(
            fraction_range(FormatProperties::VideoFramerate),
            (fraction(0, 1), fraction(0, 1), fraction(1000, 1))
        );
    }

    #[test]
    fn max_framerate_prefers_the_highest_rate() {
        assert_eq!(
            fraction_range(FormatProperties::VideoMaxFramerate),
            (fraction(1000, 1), fraction(0, 1), fraction(1000, 1))
        );
    }

    #[test]
    fn negotiated_rate_prefers_max_framerate() {
        // KWin: variable rate (0/1), paced by maxFramerate.
        assert_eq!(
            negotiated_rate_hz(fraction(0, 1), fraction(120, 1)),
            Some(120.0)
        );
        assert_eq!(
            negotiated_rate_hz(fraction(60, 1), fraction(0, 1)),
            Some(60.0)
        );
        let ntsc = negotiated_rate_hz(fraction(0, 1), fraction(60_000, 1001)).unwrap();
        assert!((ntsc - 59.94).abs() < 0.01, "{ntsc}");
        // Unset, variable or malformed: unknown.
        assert_eq!(negotiated_rate_hz(fraction(0, 1), fraction(0, 1)), None);
        assert_eq!(negotiated_rate_hz(fraction(0, 0), fraction(5, 0)), None);
    }

    #[test]
    fn enum_format_pod_is_a_valid_pod() {
        let bytes = enum_format_pod().unwrap();
        assert!(Pod::from_bytes(&bytes).is_some());
    }
}
