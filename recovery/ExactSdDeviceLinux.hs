{-# LANGUAGE CApiFFI #-}
{-# LANGUAGE ForeignFunctionInterface #-}
module ExactSdDeviceLinux (reader, writer) where

import Control.Exception (bracket, onException)
import Control.Monad (forM, forM_, when)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.Bits ((.|.))
import Data.Char (isAsciiLower)
import Data.Word (Word64)
import ExactSdMedium
import Foreign.C.Error (throwErrnoIfMinus1, throwErrnoIfMinus1_)
import Foreign.C.String (CString, withCString)
import Foreign.C.Types (CInt(..), CUInt(..), CULong(..))
import Foreign.Marshal.Alloc (alloca)
import Foreign.Ptr (Ptr, castPtr, nullPtr)
import Foreign.Storable (Storable, peek)
import qualified FujiAF.Host as H
import System.Directory (canonicalizePath, doesFileExist, listDirectory, pathIsSymbolicLink)
import System.FilePath ((</>), takeFileName)
import System.IO (Handle, IOMode(ReadMode), hClose, withBinaryFile)
import System.Posix.Files (FileStatus, deviceID, fileID, getFdStatus, getSymbolicLinkStatus, getFileStatus, isBlockDevice, specialDeviceID)
import System.Posix.IO (closeFd, dup, fdToHandle)
import System.Posix.Types (Fd(..))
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

data Access = Verify | Prepare deriving (Eq)

data Snapshot = Snapshot MediaInstance ByteCount SectorBytes deriving Eq

reader :: ReaderById -> ReadMedium
reader byId = ReadMedium (useDevice Verify byId)

writer :: ReaderById -> WriteMedium
writer byId = WriteMedium (useDevice Prepare byId)

blockQuery :: Storable a => String -> CULong -> Fd -> IO a
blockQuery label request (Fd fd) = alloca $ \pointer -> do
  throwErrnoIfMinus1_ label (ioctl fd request (castPtr pointer))
  peek pointer

useDevice :: Access -> ReaderById -> (MediaInstance -> ByteCount -> SectorBytes -> Handle -> IO a) -> IO a
useDevice access byId use = do
  (path, designated) <- selectedNode byId
  let mode = case access of Verify -> readOnly; Prepare -> readWrite
      flags = mode .|. exclusive .|. nofollow .|. cloexec .|. nonblock
      openBlock = withCString path $ \cpath -> Fd <$> throwErrnoIfMinus1 "exclusive whole SD device open" (openDevice cpath flags)
  bracket openBlock closeFd $ \fd@(Fd raw) -> do
    initial@(Snapshot instanceId bytes sector) <- snapshot byId path designated fd
    result <- bracket (dup fd >>= \d -> fdToHandle d `onException` closeFd d) hClose (use instanceId bytes sector)
    verifyUnchanged initial path designated fd
    when (access == Prepare) $ do
      fileSynchronise fd
      throwErrnoIfMinus1_ "flush and invalidate exact SD device buffers" (ioctl raw flushBuffers nullPtr)
      verifyUnchanged initial path designated fd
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

blockNumber :: FileStatus -> String
blockNumber st = show (majorNumber raw) ++ ":" ++ show (minorNumber raw)
  where raw = fromIntegral (specialDeviceID st)

snapshot :: ReaderById -> FilePath -> FileStatus -> Fd -> IO Snapshot
snapshot byId path designated fd = do
  opened <- getFdStatus fd
  (now, current) <- selectedNode byId
  H.ensure (now == path && sameNode designated current && sameNode current opened) "opened SD device differs from the selected by-id node"
  let number = blockNumber opened
      sys = "/sys/dev/block" </> number
  sysPath <- canonicalizePath sys
  H.ensure (takeFileName sysPath == takeFileName path) "opened SD node does not match its sysfs disk"
  removable <- words <$> linuxFact (sys </> "removable")
  H.ensure (removable == ["1"]) "exact SD target is not a removable whole disk"
  checkIdleDisk sys number
  size <- blockQuery "read exact SD device byte count" getSize fd :: IO Word64
  sector <- blockQuery "read exact SD device logical sector size" getSector fd :: IO CInt
  sequenceId <- blockQuery "read exact SD kernel disk sequence" getDiskSequence fd
  boot <- words <$> linuxFact "/proc/sys/kernel/random/boot_id"
  host <- case boot of [value] -> pure value; _ -> H.failH "host boot identity is unavailable"
  H.ensure (sector > 0 && sequenceId > 0) "exact SD device geometry or kernel disk identity is unavailable"
  pure (Snapshot (MediaInstance host path (fromIntegral (specialDeviceID opened)) (fromIntegral (fileID opened)) sequenceId)
    (ByteCount size) (SectorBytes (fromIntegral sector)))

linuxFact :: FilePath -> IO String
linuxFact path = withBinaryFile path ReadMode $ \h -> do
  let cap = 1024 * 1024
  bytes <- B.hGet h (cap + 1)
  H.ensure (B.length bytes <= cap) "Linux storage fact exceeds its input cap"
  pure (C.unpack bytes)

checkIdleDisk :: FilePath -> String -> IO ()
checkIdleDisk sys number = do
  children <- listDirectory sys
  partitions <- fmap concat $ forM children $ \name -> do
    let child = sys </> name
    partition <- doesFileExist (child </> "partition")
    if partition then pure [child] else pure []
  ids <- forM partitions $ \part -> do
    fact <- words <$> linuxFact (part </> "dev")
    case fact of [dev] -> pure dev; _ -> H.failH "cannot identify an SD partition"
  let diskIds = number : ids
  forM_ (sys : partitions) $ \entry -> do
    holders <- listDirectory (entry </> "holders")
    H.ensure (null holders) "SD disk or partition has a kernel holder"
  mounts <- lines <$> linuxFact "/proc/self/mountinfo"
  H.ensure (not (null mounts)) "cannot establish Linux mount state"
  forM_ mounts $ \line -> case words line of
    _:_:mounted:_ -> H.ensure (mounted `notElem` diskIds) "SD disk or partition is mounted"
    _ -> H.failH "cannot parse Linux mount information"
  swaps <- lines <$> linuxFact "/proc/swaps"
  case swaps of
    header:entries | take 1 (words header) == ["Filename"] -> forM_ entries $ \line -> case words line of
      source:_:_ -> do
        status <- getFileStatus source
        H.ensure (not (isBlockDevice status && blockNumber status `elem` diskIds)) "SD disk or partition is active swap"
      _ -> H.failH "cannot parse Linux swap information"
    _ -> H.failH "cannot establish Linux swap state"
