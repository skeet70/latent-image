use super::*;
use xm1_vendor_protocol::{filesystem_catalog::EntryLocation, media_parser::{MediaError, movie::{DecodedMovieRaster, MovieCodec, MovieColourPolicy, MovieFrameIdentity, MoviePackets}}, playback_browse::MovieBrowse};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SelectedMovieFrameIdentity {
    pub path: MediaPath,
    pub entry: EntryLocation,
    pub frame: MovieFrameIdentity,
}

#[derive(Debug, Eq, PartialEq)]
pub struct BoundMovieFrame { owner: RenderOwner, identity: SelectedMovieFrameIdentity, batch: OutputBatch }
impl BoundMovieFrame {
    pub fn identity(&self) -> &SelectedMovieFrameIdentity { &self.identity }
    pub fn batch(&self) -> OutputBatch { self.batch }
}

#[derive(Debug, Eq, PartialEq)]
pub struct PresentedMovieFrame { pub identity: SelectedMovieFrameIdentity, pub batch: OutputBatch }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MovieRenderError {
    Selection(BrowseError), Media(MediaError), MissingFrame, Identity, Raster(RasterError), Render(RenderOutputError<RasterError>),
}

impl<Q: ApplicationTransport, I: SectorIo, D: BackupDriver, C: SettingsConfiguration, P: MountedPickerPort>
    MountedOrdinaryApplication<'_, '_, '_, '_, '_, Q, I, D, C, P> {
    /// Matching sample metadata does not authenticate pixel contents: `decode`
    /// must be a trusted decoder of the supplied packet lease.
    pub fn render_selected_movie_frame<F: DecodedMovieRaster>(&mut self, browse: &MovieBrowse, ordinal: u32,
        mode: OutputMode, colour: MovieColourPolicy,
        decode: impl FnOnce(&mut MoviePackets<'_, I>, u32, MovieColourPolicy) -> Result<Option<F>, MediaError>,
    ) -> Result<BoundMovieFrame, MovieRenderError> {
        self.renderer.require_raster(mode).map_err(|e| MovieRenderError::Render(RenderOutputError::Context(e)))?;
        let (frame, identity) = self.actor.with_external_access(|services| {
            let mut selected = services.mount.frames.inspect_movie(browse).map_err(MovieRenderError::Selection)?;
            let path = *selected.path();
            let entry = selected.entry().location;
            let mut packets = selected.open_packets().map_err(MovieRenderError::Selection)?;
            let result = (|| {
                let frame = decode(&mut packets, ordinal, colour).map_err(MovieRenderError::Media)?.ok_or(MovieRenderError::MissingFrame)?;
                let id = frame.identity();
                let avc = packets.avc_description();
                if id.ordinal != ordinal || id.colour != colour || id.dimensions != (avc.width, avc.height)
                    || packets.packet_at(MovieCodec::H264, ordinal).map_err(MovieRenderError::Media)? != Some(id.packet) {
                    return Err(MovieRenderError::Identity);
                }
                Ok((frame, SelectedMovieFrameIdentity { path, entry, frame: id }))
            })();
            packets.close().map_err(|e| MovieRenderError::Media(e.into()))?;
            result
        })?;
        let (width, height) = identity.frame.dimensions;
        let raster = RgbRaster::new(width.into(), height.into(), frame.rgb8()).map_err(MovieRenderError::Raster)?;
        let batch = self.renderer.render_raster(mode, raster).map_err(MovieRenderError::Render)?;
        Ok(BoundMovieFrame { owner: self.actor.render_owner(), identity, batch })
    }

    pub fn submit_movie_member<E>(&mut self, movie: &BoundMovieFrame, member: SurfaceFrame,
        submit: impl FnOnce(SurfaceAttachment, &[u8]) -> Result<(), SubmissionError<E>>,
    ) -> Result<Result<(), SubmissionError<E>>, JoinError> {
        self.submit_media_member(movie.owner, movie.batch, member, submit)
    }
    pub fn acknowledge_movie_member(&mut self, movie: &BoundMovieFrame, attachment: SurfaceAttachment)
        -> Result<Option<PresentedMovieFrame>, JoinError> {
        Ok(self.acknowledge_media_member(movie.owner, movie.batch, attachment)?
            .map(|output| PresentedMovieFrame { identity: movie.identity, batch: output.batch }))
    }
    pub fn cancel_movie_frame(&mut self, movie: &BoundMovieFrame) -> Result<(), JoinError> {
        self.cancel_media(movie.owner, movie.batch)
    }
}
