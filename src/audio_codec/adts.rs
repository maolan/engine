use oxideav_core::{
    CodecId, CodecParameters, Decoder, Demuxer, Frame, MediaType, Packet, SampleFormat, StreamInfo,
    TimeBase,
};
use std::io;

pub(super) struct AdtsDemuxer {
    input: Box<dyn oxideav_core::ReadSeek>,
    streams: Vec<StreamInfo>,
    next: Option<Packet>,
    next_pts: i64,
}

impl AdtsDemuxer {
    pub(super) fn open(mut input: Box<dyn oxideav_core::ReadSeek>) -> io::Result<Self> {
        let (packet, params) = Self::read_packet(&mut input, 0)?;
        let stream = StreamInfo {
            index: 0,
            time_base: TimeBase::new(1, params.sample_rate.unwrap_or(44_100) as i64),
            duration: None,
            start_time: Some(0),
            params,
        };
        Ok(Self {
            input,
            streams: vec![stream],
            next: Some(packet),
            next_pts: 1_024,
        })
    }

    pub(super) fn read_packet(
        input: &mut dyn oxideav_core::ReadSeek,
        pts: i64,
    ) -> io::Result<(Packet, CodecParameters)> {
        let mut header = [0_u8; 7];
        input.read_exact(&mut header)?;
        let (adts, _) = oxideav_aac::adts::AdtsHeader::parse(&header)
            .map_err(|e| io::Error::other(format!("Invalid ADTS header: {e}")))?;
        let mut data = vec![0_u8; adts.aac_frame_length as usize];
        data[..7].copy_from_slice(&header);
        input.read_exact(&mut data[7..])?;
        let mut params = CodecParameters::audio(CodecId::new("aac"));
        params.media_type = MediaType::Audio;
        params.channels = Some(u16::from(adts.channel_configuration.max(1)));
        params.sample_rate = Some(adts.sample_rate());
        params.sample_format = Some(SampleFormat::S16);
        let mut packet = Packet::new(0, TimeBase::new(1, adts.sample_rate() as i64), data);
        packet.pts = Some(pts);
        packet.dts = Some(pts);
        packet.duration = Some(1_024 * i64::from(adts.number_of_raw_data_blocks_in_frame));
        packet.flags.keyframe = true;
        Ok((packet, params))
    }
}

impl Demuxer for AdtsDemuxer {
    fn format_name(&self) -> &str {
        "adts"
    }

    fn streams(&self) -> &[StreamInfo] {
        &self.streams
    }

    fn next_packet(&mut self) -> oxideav_core::Result<Packet> {
        if let Some(packet) = self.next.take() {
            return Ok(packet);
        }
        match Self::read_packet(&mut *self.input, self.next_pts) {
            Ok((packet, _)) => {
                self.next_pts += packet.duration.unwrap_or(1_024);
                Ok(packet)
            }
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Err(oxideav_core::Error::Eof),
            Err(e) => Err(oxideav_core::Error::other(e.to_string())),
        }
    }
}

pub(super) struct RawAacDecoder {
    inner: Box<dyn Decoder>,
    config: oxideav_aac::asc::AudioSpecificConfig,
}

impl RawAacDecoder {
    pub(super) fn new(
        inner: Box<dyn Decoder>,
        config: oxideav_aac::asc::AudioSpecificConfig,
    ) -> Self {
        Self { inner, config }
    }
}

impl Decoder for RawAacDecoder {
    fn codec_id(&self) -> &CodecId {
        self.inner.codec_id()
    }

    fn send_packet(&mut self, packet: &Packet) -> oxideav_core::Result<()> {
        if !(1..=4).contains(&self.config.aot) {
            return Err(oxideav_core::Error::unsupported(format!(
                "AAC object type {} cannot be carried in ADTS",
                self.config.aot
            )));
        }
        let frame_length = packet.data.len().saturating_add(7);
        let header = oxideav_aac::adts::AdtsHeader {
            mpeg_version_mpeg2: false,
            protection_absent: true,
            profile: self.config.aot - 1,
            sampling_frequency_index: self.config.sampling_frequency_index,
            channel_configuration: self.config.channel_configuration,
            aac_frame_length: u16::try_from(frame_length)
                .map_err(|_| oxideav_core::Error::invalid("AAC access unit is too large"))?,
            adts_buffer_fullness: 0x7ff,
            number_of_raw_data_blocks_in_frame: 1,
        };
        let mut framed = Vec::with_capacity(frame_length);
        framed.extend_from_slice(
            &header
                .write()
                .map_err(|e| oxideav_core::Error::other(e.to_string()))?,
        );
        framed.extend_from_slice(&packet.data);
        let mut packet = packet.clone();
        packet.data = framed;
        self.inner.send_packet(&packet)
    }

    fn receive_frame(&mut self) -> oxideav_core::Result<Frame> {
        self.inner.receive_frame()
    }

    fn flush(&mut self) -> oxideav_core::Result<()> {
        self.inner.flush()
    }

    fn reset(&mut self) -> oxideav_core::Result<()> {
        self.inner.reset()
    }

    fn output_params(&self) -> Option<CodecParameters> {
        self.inner.output_params()
    }

    fn output_params_generation(&self) -> u64 {
        self.inner.output_params_generation()
    }
}
