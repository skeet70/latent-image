{-# LANGUAGE CApiFFI #-}
{-# LANGUAGE OverloadedStrings #-}
module FujiAF.Rtb4XhciOwner
  ( XhciOwner, ControllerRetirement(..), withXhciOwner
  , armOwnerEpoch, ownerCutSource, controllerRetirement
  ) where

#include <fcntl.h>
#include <linux/magic.h>
#include <sys/vfs.h>
#include <unistd.h>

import Control.Concurrent.MVar (MVar, modifyMVar_, newMVar, withMVar)
import Control.Exception (bracket)
import Control.Monad (unless, void)
import Data.Bits ((.|.))
import qualified Data.ByteString.Char8 as B
import Data.Word (Word64)
import Foreign.C.Error (throwErrnoIfMinus1)
import Foreign.C.String (CString, withCString)
import Foreign.C.Types (CChar, CInt(..), CLong(..), CSize(..))
import Foreign.Marshal.Alloc (allocaBytes, allocaBytesAligned)
import Foreign.Ptr (Ptr)
import Foreign.Storable (peekByteOff)
import FujiAF.Rtb4CutGuard (ControllerRead(..), CutOwner(..), ReadPhase(..))
import FujiAF.Rtb4PacketAuthority (AttachmentEpoch(..))
import System.Posix.Files (fileOwner, getFdStatus, isDirectory)
import System.Posix.IO (closeFd)
import System.Posix.Types (COff(..), CSsize(..), Fd(..))

foreign import capi safe "fcntl.h openat" openAt :: CInt -> CString -> CInt -> IO CInt
foreign import capi unsafe "fcntl.h fcntl" duplicate :: CInt -> CInt -> CInt -> IO CInt
foreign import capi safe "sys/vfs.h fstatfs" filesystem :: CInt -> Ptr () -> IO CInt
foreign import capi safe "unistd.h pread" readAt :: CInt -> Ptr CChar -> CSize -> COff -> IO CSsize
foreign import capi safe "unistd.h pwrite" writeAt :: CInt -> Ptr CChar -> CSize -> COff -> IO CSsize

data Attributes = Attributes { phaseFd :: !Fd, retirementFd :: !Fd, armFd :: !Fd, abortFd :: !Fd }
newtype XhciOwner = XhciOwner (MVar (Maybe Attributes))

data ControllerRetirement = RetirementPending !AttachmentEpoch | RetirementMatched !AttachmentEpoch | RetirementFault !AttachmentEpoch
  deriving (Eq, Show)

withXhciOwner :: Fd -> (XhciOwner -> IO a) -> IO a
withXhciOwner dir@(Fd controller) action = do
  status <- getFdStatus dir
  unless (isDirectory status && fileOwner status == 0) (ioError (userError "untrusted RTB4 controller directory"))
  allocaBytesAligned #{size struct statfs} #{alignment struct statfs} $ \stats -> do
    void (throwErrnoIfMinus1 "checking RTB4 controller filesystem" (filesystem controller stats))
    magic <- #{peek struct statfs, f_type} stats :: IO CLong
    unless (magic == #{const SYSFS_MAGIC}) (ioError (userError "RTB4 controller is not on sysfs"))
  openAttribute "rtb4_read_phase" #{const O_RDONLY} $ \phase ->
    openAttribute "rtb4_retirement" #{const O_RDONLY} $ \retirement ->
      openAttribute "rtb4_arm" #{const O_WRONLY} $ \arm ->
        openAttribute "rtb4_abort" #{const O_WRONLY} $ \abort ->
          bracket (newMVar (Just (Attributes phase retirement arm abort)))
            (\held -> modifyMVar_ held (const (pure Nothing))) (action . XhciOwner)
  where
    openAttribute name mode = bracket (withCString name $ \at -> do
      let flags = mode .|. #{const O_CLOEXEC} .|. #{const O_NOFOLLOW}
      Fd <$> throwErrnoIfMinus1 name (openAt controller at flags)) closeFd

useAttribute :: XhciOwner -> (Attributes -> Fd) -> (CInt -> IO a) -> IO a
useAttribute (XhciOwner held) attribute action = bracket borrow closeFd (\(Fd fd) -> action fd)
  where
    borrow = withMVar held $ \entry -> case entry of
      Nothing -> ioError (userError "RTB4 controller owner has expired")
      Just attributes -> case attribute attributes of
        Fd fd -> Fd <$> throwErrnoIfMinus1 "pinning RTB4 controller attribute" (duplicate fd #{const F_DUPFD_CLOEXEC} 0)

readState :: XhciOwner -> (Attributes -> Fd) -> (AttachmentEpoch -> B.ByteString -> Maybe a) -> IO a
readState owner attribute parse = useAttribute owner attribute $ \fd -> allocaBytes capacity $ \buffer -> do
  count <- fromIntegral <$> throwErrnoIfMinus1 "reading RTB4 controller state" (readAt fd buffer (fromIntegral capacity) 0)
  unless (count > 0 && count < capacity) (ioError (userError "incomplete RTB4 controller state"))
  bytes <- B.packCStringLen (buffer, count)
  case B.words bytes of
    [number, state]
      | Just (value, rest) <- B.readInteger number
      , B.null rest && value >= 0 && value <= toInteger (maxBound :: Word64)
      , Just observed <- parse (AttachmentEpoch (fromIntegral value)) state -> pure observed
    _ -> ioError (userError "invalid RTB4 controller state")
  where capacity = 64

writeCommand :: XhciOwner -> (Attributes -> Fd) -> B.ByteString -> IO ()
writeCommand owner attribute bytes = useAttribute owner attribute $ \fd -> B.useAsCStringLen bytes $ \(buffer, count) -> do
  written <- throwErrnoIfMinus1 "writing RTB4 controller command" (writeAt fd buffer (fromIntegral count) 0)
  unless (written == fromIntegral count) (ioError (userError "short RTB4 controller command"))

armOwnerEpoch :: XhciOwner -> AttachmentEpoch -> IO ()
armOwnerEpoch owner (AttachmentEpoch epoch) = writeCommand owner armFd (B.pack (show epoch ++ "\n"))

ownerCutSource :: XhciOwner -> CutOwner
ownerCutSource owner = CutOwner (readState owner phaseFd parse) (writeCommand owner abortFd "1\n")
  where
    parse epoch state = ControllerRead epoch <$> case state of
      "awaiting-read" -> Just AwaitingRead
      "submitted" -> Just Submitted
      "sealed" -> Just Sealed
      "fault" -> Just Faulted
      _ -> Nothing

controllerRetirement :: XhciOwner -> IO ControllerRetirement
controllerRetirement owner = readState owner retirementFd $ \epoch state -> case state of
  "pending" -> Just (RetirementPending epoch)
  "retired" -> Just (RetirementMatched epoch)
  "fault" -> Just (RetirementFault epoch)
  _ -> Nothing
