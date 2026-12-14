{-# LANGUAGE CApiFFI #-}
{-# LANGUAGE ForeignFunctionInterface #-}
module ExactSdDeviceLinux (reader, writer) where

import Control.Exception (bracket, onException)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.Bits ((.|.))
import Data.Char (isAsciiLower)
import Data.Word (Word64)
import ExactSdLinuxPolicy (LinuxFacts(..), SwapBacking(..), checkIdleDisk)
import ExactSdMedium
import Foreign.C.Error (throwErrnoIfMinus1, throwErrnoIfMinus1_)
import Foreign.C.String (CString, withCString)
import Foreign.C.Types (CInt(..), CUInt(..), CULong(..))
import Foreign.Marshal.Alloc (alloca)
import Foreign.Ptr (Ptr, castPtr, nullPtr)
import Foreign.Storable (Storable, peek)
import qualified FujiAF.Host as H
import System.Directory (canonicalizePath, listDirectory, pathIsSymbolicLink)
import System.FilePath ((</>), takeFileName)
import System.IO (Handle, IOMode(ReadMode), hClose, withBinaryFile)
import System.Posix.Files (FileStatus, deviceID, fileID, getFdStatus, getSymbolicLinkStatus, getFileStatus, isBlockDevice, isRegularFile, specialDeviceID)
import System.Posix.IO (closeFd, dup, fdToHandle)
import System.Posix.Types (DeviceID, Fd(..))
import System.Posix.Unistd (fileSynchronise)

foreign import capi safe "fcntl.h open" openDevice :: CString -> CInt -> IO CInt
foreign import capi unsafe "fcntl.h value O_CLOEXEC" cloexec :: CInt
foreign import capi unsafe "fcntl.h value O_NOFOLLOW" nofollow :: CInt
foreign import capi unsafe "fcntl.h value O_EXCL" exclusive :: CInt
foreign import capi unsafe "fcntl.h value O_NONBLOCK" nonblock :: CInt
foreign import capi unsafe "fcntl.h value O_RDONLY" readOnly :: CInt
foreign import capi unsafe "fcntl.h value O_RDWR" readWrite :: CInt
foreign import capi safe "sys/ioctl.h ioctl" ioctl :: CInt -> CULong -> Ptr () -> IO CInt
foreign import capi unsafe "linux/fs.h value BLKGETSIZE64" getSize :: CULong
foreign import capi unsafe "linux/fs.h value BLKSSZGET" getSector :: CULong
foreign import capi unsafe "linux/fs.h value BLKGETDISKSEQ" getDiskSequence :: CULong
foreign import capi unsafe "linux/fs.h value BLKFLSBUF" flushBuffers :: CULong
foreign import capi unsafe "sys/sysmacros.h major" majorNumber :: CULong -> CUInt
foreign import capi unsafe "sys/sysmacros.h minor" minorNumber :: CULong -> CUInt

data Access = Verify | Prepare

data Snapshot = Snapshot MediaInstance ByteCount SectorBytes deriving Eq

reader :: ReaderById -> ReadMedium
reader byId = ReadMedium $ \use ->
  useDevice Verify byId $ \instanceId bytes sector _ _ handle -> use instanceId bytes sector handle

writer :: ReaderById -> WriteMedium
writer byId = WriteMedium $ \use ->
  useDevice Prepare byId $ \instanceId bytes sector fd@(Fd raw) unchanged handle -> do
    let flush label = throwErrnoIfMinus1_ label (ioctl raw flushBuffers nullPtr)
        preflight = do
          unchanged
          flush "preflight exact SD cache flush authority"
          unchanged
    result <- use instanceId bytes sector preflight handle
    unchanged
    fileSynchronise fd
    flush "flush and invalidate written SD device buffers"
    pure result

blockQuery :: Storable a => String -> CULong -> Fd -> IO a
blockQuery label request (Fd fd) = alloca $ \pointer -> do
  throwErrnoIfMinus1_ label (ioctl fd request (castPtr pointer))
  peek pointer

useDevice :: Access -> ReaderById -> (MediaInstance -> ByteCount -> SectorBytes -> Fd -> IO () -> Handle -> IO a) -> IO a
useDevice access byId use = do
  (path, designated) <- selectedNode byId
  let mode = case access of Verify -> readOnly; Prepare -> readWrite
      flags = mode .|. exclusive .|. nofollow .|. cloexec .|. nonblock
      openBlock = withCString path $ \cpath -> Fd <$> throwErrnoIfMinus1 "exclusive whole SD device open" (openDevice cpath flags)
  bracket openBlock closeFd $ \fd -> do
    initial@(Snapshot instanceId bytes sector) <- snapshot byId path designated fd
    let unchanged = verifyUnchanged initial path designated fd
    result <- bracket (dup fd >>= \d -> fdToHandle d `onException` closeFd d) hClose
      (use instanceId bytes sector fd unchanged)
    unchanged
    pure result
  where
    verifyUnchanged initial path designated fd = do
      current <- snapshot byId path designated fd
      H.ensure (current == initial) "reader, disk instance or geometry changed inside a verification phase"

selectedNode :: ReaderById -> IO (FilePath, FileStatus)
selectedNode byId = do
  let link = readerPath byId
  isLink <- pathIsSymbolicLink link
  H.ensure isLink "reader by-id must be a kernel device symlink"
  node <- canonicalizePath link
  case node of
    ['/', 'd', 'e', 'v', '/', 's', 'd', x] | isAsciiLower x -> pure ()
    _ -> H.failH "reader by-id does not resolve to a whole /dev/sdX device"
  status <- getSymbolicLinkStatus node
  H.ensure (isBlockDevice status) "reader by-id did not resolve to a block node"
  pure (node, status)

sameNode :: FileStatus -> FileStatus -> Bool
sameNode a b = isBlockDevice a && isBlockDevice b
  && deviceID a == deviceID b && fileID a == fileID b && specialDeviceID a == specialDeviceID b

blockNumber :: DeviceID -> DeviceNumber
blockNumber dev = DeviceNumber (fromIntegral (majorNumber raw)) (fromIntegral (minorNumber raw))
  where raw = fromIntegral dev

sysBlock :: DeviceNumber -> FilePath
sysBlock (DeviceNumber major minor) = "/sys/dev/block" </> (show major ++ ":" ++ show minor)

snapshot :: ReaderById -> FilePath -> FileStatus -> Fd -> IO Snapshot
snapshot byId path designated fd = do
  opened <- getFdStatus fd
  (now, current) <- selectedNode byId
  H.ensure (now == path && sameNode designated current && sameNode current opened) "opened SD device differs from the selected by-id node"
  let number = blockNumber (specialDeviceID opened)
      sys = sysBlock number
  sysPath <- resolveBlockDirectory linuxFacts number
  H.ensure (takeFileName sysPath == takeFileName path) "opened SD node does not match its sysfs disk"
  removable <- words <$> linuxFact (sys </> "removable")
  H.ensure (removable == ["1"]) "exact SD target is not a removable whole disk"
  inventory <- checkIdleDisk linuxFacts sysPath number
  size <- blockQuery "read exact SD device byte count" getSize fd :: IO Word64
  sector <- blockQuery "read exact SD device logical sector size" getSector fd :: IO CInt
  sequenceId <- blockQuery "read exact SD kernel disk sequence" getDiskSequence fd
  sysSequence <- words <$> linuxFact (sys </> "diskseq")
  H.ensure (sysSequence == [show sequenceId]) "sysfs disk generation differs from the open descriptor"
  boot <- words <$> linuxFact "/proc/sys/kernel/random/boot_id"
  host <- case boot of [value] -> pure value; _ -> H.failH "host boot identity is unavailable"
  H.ensure (sector > 0 && sequenceId > 0) "exact SD device geometry or kernel disk identity is unavailable"
  pure (Snapshot (MediaInstance host path (fromIntegral (specialDeviceID opened)) (fromIntegral (fileID opened)) sequenceId inventory)
    (ByteCount size) (SectorBytes (fromIntegral sector)))

linuxFact :: FilePath -> IO String
linuxFact path = withBinaryFile path ReadMode $ \h -> do
  let cap = 1024 * 1024
  bytes <- B.hGet h (cap + 1)
  H.ensure (B.length bytes <= cap) "Linux storage fact exceeds its input cap"
  pure (C.unpack bytes)

linuxFacts :: LinuxFacts
linuxFacts = LinuxFacts listDirectory linuxFact blockDirectory swapBacking
  where
    blockDirectory number = do
      let link = sysBlock number
      linked <- pathIsSymbolicLink link
      H.ensure linked "missing sysfs reverse block symlink"
      canonicalizePath link
    swapBacking source = do
      status <- getFileStatus source
      if isBlockDevice status
        then pure (SwapPartition (blockNumber (specialDeviceID status)))
        else if isRegularFile status
          then pure (SwapFile (blockNumber (deviceID status)))
          else H.failH "Linux swap source is neither a block device nor a regular file"
