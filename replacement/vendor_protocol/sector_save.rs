#![no_std]

use xm1_save_file_machine::machine::{FileReply, OpenMode, SaveWorker};
use xm1_vendor_protocol::filesystem_catalog::CatalogError;
use xm1_vendor_protocol::filesystem_file_cpu::{FileHandle, OpenMode as FileMode};
use xm1_vendor_protocol::filesystem_runtime::SectorIo;
use xm1_vendor_protocol::filesystem_worker::{SectorFileWorker, WorkerReply, completion::MediaReport};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectorSaveError {
    Catalog(CatalogError),
    ReleaseUnavailable,
}

pub struct SectorSaveWorker<'w, 'a, I: SectorIo, R> {
    worker: &'w mut SectorFileWorker<'a, I>,
    report: R,
}

impl<'w, 'a, I: SectorIo, R: FnMut(MediaReport)> SectorSaveWorker<'w, 'a, I, R> {
    pub fn new(worker: &'w mut SectorFileWorker<'a, I>, report: R) -> Self {
        Self { worker, report }
    }

    fn deliver<T>(&mut self, reply: WorkerReply<T>) -> Result<FileReply<T>, SectorSaveError> {
        let translation = reply.status.map_err(SectorSaveError::Catalog)?;
        if let Some(report) = translation.report { (self.report)(report); }
        Ok(FileReply { status: translation.status.0, value: reply.value })
    }
}

impl<I: SectorIo, R: FnMut(MediaReport)> SaveWorker for SectorSaveWorker<'_, '_, I, R> {
    type Handle = FileHandle;
    type Error = SectorSaveError;

    fn open(&mut self, path: &str, mode: OpenMode) -> Result<FileReply<Option<FileHandle>>, Self::Error> {
        let mode = match mode { OpenMode::Create => FileMode::Write, OpenMode::Append => FileMode::Append };
        let reply = self.worker.open(path, mode);
        self.deliver(reply)
    }
    fn seek_end(&mut self, handle: FileHandle) -> Result<FileReply<u32>, Self::Error> {
        let reply = self.worker.seek_end(handle);
        self.deliver(reply)
    }
    fn write(&mut self, handle: FileHandle, data: &[u8]) -> Result<FileReply<u32>, Self::Error> {
        let reply = self.worker.write(handle, data);
        self.deliver(reply)
    }
    fn close(&mut self, handle: FileHandle) -> Result<FileReply<u32>, Self::Error> {
        let reply = self.worker.close(handle);
        self.deliver(reply)
    }
    fn delete(&mut self, path: &str) -> Result<FileReply<u32>, Self::Error> {
        let reply = self.worker.delete(path);
        self.deliver(reply)
    }
    fn release(&mut self, _: Option<FileHandle>) -> Result<FileReply<u32>, Self::Error> {
        // The retained release contract is distinct from close and delete.
        Err(SectorSaveError::ReleaseUnavailable)
    }
}
