{-# LANGUAGE CApiFFI #-}
module FujiAF.Rtb4KernelLease (acquireKernelStageLease, runKernelBenchRead, withArchiveRoot) where

#include <sys/ioctl.h>
#include "rtb4-xhci-uapi.h"

import Control.Concurrent.MVar (modifyMVar, newMVar, withMVar)
import Control.Exception (bracket, finally, mask_, onException)
import Control.Monad (unless, void, when)
import Data.Bits ((.&.))
import Data.List (partition)
import Data.Word (Word8, Word16, Word32)
import Foreign.C.Error (throwErrnoIfMinus1)
import Foreign.C.Types (CInt(..), CULong(..))
import Foreign.Marshal.Alloc (allocaBytesAligned)
import Foreign.Marshal.Array (peekArray, pokeArray)
import Foreign.Marshal.Utils (fillBytes)
import Foreign.Ptr (Ptr, nullPtr, plusPtr)
import Foreign.Storable (peekByteOff, pokeByteOff)
import qualified FujiAF.Broker as P
import FujiAF.Rtb4PacketAuthority (AttachmentEpoch(..), StageGrant, grantedStage, stageStopRequested)
import FujiAF.Rtb4ReadStage
  ( EndLease(..), GuardedPlan, IdleDecision, IdleWindow, LeaseControl(..), LeaseEnd(..), LeaseRefusal(..)
  , SoftwareDrain(..), StageLease, TransferMillis(..), issueStageLease, runRtb4BenchPass )
import FujiAF.Transport (Descriptors(..), realClock, supportedProfile)
import System.FilePath ((</>), isAbsolute)
import System.Posix.Directory (createDirectory)
import System.Posix.Files (fileMode, fileOwner, getFdStatus, isCharacterDevice, isDirectory)
import System.Posix.IO (OpenMode(ReadOnly, ReadWrite), closeFd, defaultFileFlags, openFd, OpenFileFlags(..))
import System.Posix.Types (Fd(..))
import System.Posix.User (getEffectiveUserID)

foreign import capi safe "sys/ioctl.h ioctl" ioctl :: CInt -> CULong -> Ptr () -> IO CInt

ownerIoctl :: String -> Fd -> CULong -> Ptr () -> IO Int
ownerIoctl label (Fd fd) operation buffer = fromIntegral <$> throwErrnoIfMinus1 label (ioctl fd operation buffer)

data Endpoint = Endpoint
  { address :: !Int, attributes :: !Int, packetBytes :: !Int, interval :: !Int }

data PeerKind = CameraPeer | BenchPeer

peerCode :: PeerKind -> Word8
peerCode CameraPeer = #{const XHCI_RTB4_CAMERA_PEER}
peerCode BenchPeer = #{const XHCI_RTB4_BENCH_PEER}

peerDevice :: PeerKind -> FilePath
peerDevice CameraPeer = "/dev/rtb4-owner"
peerDevice BenchPeer = "/dev/rtb4-bench-owner"

readProfile :: PeerKind -> AttachmentEpoch -> Fd -> IO (Maybe Descriptors)
readProfile peer expected fd = allocaBytesAligned #{size struct xhci_rtb4_profile} #{alignment struct xhci_rtb4_profile} $ \profile -> do
  result <- ownerIoctl "RTB4 attachment profile" fd #{const XHCI_RTB4_PROFILE} profile
  unless (result == 0) (P.reject "RTB4 profile returned an unexpected length")
  epoch <- AttachmentEpoch <$> #{peek struct xhci_rtb4_profile, epoch} profile
  peerKind <- #{peek struct xhci_rtb4_profile, peer_kind} profile :: IO Word8
  if epoch == expected && peerKind == peerCode peer
    then Just <$> parseProfile profile
    else pure Nothing

parseProfile :: Ptr () -> IO Descriptors
parseProfile profile = do
  count <- byte (#{peek struct xhci_rtb4_profile, endpoint_count} profile)
  unless (count >= 2 && count <= #{const XHCI_RTB4_MAX_ENDPOINTS}) (P.reject "RTB4 profile has an unsupported endpoint count")
  let endpoints = profile `plusPtr` #{offset struct xhci_rtb4_profile, endpoints}
  entries <- mapM (readEndpoint . (endpoints `plusPtr`) . (* #{size struct xhci_rtb4_endpoint})) [0 .. count - 1]
  case partition ((== 2) . (.&. 3) . attributes) entries of
    ([a, b], extras)
      | let (input, output) = if address a == #{const XHCI_RTB4_BULK_IN_ENDPOINT} then (a, b) else (b, a)
      , address input == #{const XHCI_RTB4_BULK_IN_ENDPOINT}
      , address output == #{const XHCI_RTB4_BULK_OUT_ENDPOINT} -> do
          config <- byte (#{peek struct xhci_rtb4_profile, configuration} profile)
          number <- byte (#{peek struct xhci_rtb4_profile, interface_number} profile)
          alt <- byte (#{peek struct xhci_rtb4_profile, alternate_setting} profile)
          cls <- byte (#{peek struct xhci_rtb4_profile, interface_class} profile)
          sub <- byte (#{peek struct xhci_rtb4_profile, interface_subclass} profile)
          proto <- byte (#{peek struct xhci_rtb4_profile, interface_protocol} profile)
          let descriptor = Descriptors config number alt cls sub proto
                (address input) (address output) (packetBytes input) (packetBytes output)
                (interval input) (interval output)
                [(address e, attributes e, packetBytes e, interval e) | e <- extras]
          unless (supportedProfile descriptor) (P.reject "RTB4 profile is not a supported FF80 interface")
          pure descriptor
    _ -> P.reject "RTB4 profile does not have the retained high-speed bulk pair"
  where
    byte :: IO Word8 -> IO Int
    byte = fmap fromIntegral
    readEndpoint :: Ptr () -> IO Endpoint
    readEndpoint ep = do
      packet <- #{peek struct xhci_rtb4_endpoint, packet_bytes} ep :: IO Word16
      Endpoint <$> byte (#{peek struct xhci_rtb4_endpoint, address} ep)
        <*> byte (#{peek struct xhci_rtb4_endpoint, attributes} ep)
        <*> pure (fromIntegral packet)
        <*> byte (#{peek struct xhci_rtb4_endpoint, interval} ep)

data KernelTransfer = Control ![Word8] | Output ![Word8] | Input !Int

kernelTransfer :: Descriptors -> P.Transfer -> IO KernelTransfer
kernelTransfer descriptor transfer = case transfer of
  P.ControlWrite 0x43 0 0 0 payload | length payload == #{const XHCI_RTB4_CONTROL_BYTES} -> pure (Control payload)
  P.BulkOut endpoint payload | endpoint == outputEndpoint descriptor -> pure (Output payload)
  P.BulkIn endpoint count | endpoint == inputEndpoint descriptor -> pure (Input count)
  _ -> P.reject "transfer does not match the RTB4 attachment"

exchange :: Fd -> Descriptors -> P.Transfer -> TransferMillis -> IO (Int, [Word8])
exchange fd descriptor transfer (TransferMillis deadline) = do
  shape <- kernelTransfer descriptor transfer
  let (kind, count, writePayload) = case shape of
        Control payload -> (#{const XHCI_RTB4_CONTROL_OUT}, length payload, payload)
        Output payload -> (#{const XHCI_RTB4_BULK_OUT}, length payload, payload)
        Input size -> (#{const XHCI_RTB4_BULK_IN}, size, [])
      wireSize = #{size struct xhci_rtb4_io}
      timeout = min deadline #{const XHCI_RTB4_TRANSFER_MS}
  unless (timeout > 0 && count > 0 && count <= #{const XHCI_RTB4_TRANSFER_BYTES})
    (P.reject "RTB4 transfer exceeds its length or time budget")
  allocaBytesAligned wireSize #{alignment struct xhci_rtb4_io} $ \frame -> do
    fillBytes frame 0 wireSize
    #{poke struct xhci_rtb4_io, kind} frame (kind :: Word32)
    #{poke struct xhci_rtb4_io, length} frame (fromIntegral count :: Word32)
    #{poke struct xhci_rtb4_io, timeout_ms} frame (fromIntegral timeout :: Word32)
    let bytes = frame `plusPtr` #{offset struct xhci_rtb4_io, data}
    pokeArray bytes writePayload
    actual <- ownerIoctl "RTB4 leased transfer" fd #{const XHCI_RTB4_IO} frame
    unless (actual == count) (P.reject "short RTB4 leased transfer")
    reply <- case shape of Input _ -> peekArray actual bytes; _ -> pure []
    pure (actual, reply)

openKernelPeer :: PeerKind -> AttachmentEpoch -> IO (Maybe (Fd, Descriptors))
openKernelPeer peer expected = mask_ $ do
  fd <- openFd (peerDevice peer) ReadWrite defaultFileFlags { cloexec = True, nofollow = True }
  admitted <- check fd `onException` closeFd fd
  case admitted of
    Nothing -> closeFd fd >> pure Nothing
    Just descriptor -> pure (Just (fd, descriptor))
  where
    check fd = do
      status <- getFdStatus fd
      unless (isCharacterDevice status && fileOwner status == 0)
        (P.reject "RTB4 owner is not a trusted device node")
      readProfile peer expected fd

sealKernelPeer :: Fd -> IO ()
sealKernelPeer lease = do
  result <- ownerIoctl "RTB4 owner seal" lease #{const XHCI_RTB4_SEAL} nullPtr
  unless (result == 0) (P.reject "RTB4 owner returned an unexpected seal result")

acquireKernelStageLease :: StageGrant -> AttachmentEpoch -> (IdleWindow -> IO IdleDecision)
  -> IO (Either LeaseRefusal StageLease)
acquireKernelStageLease grant expected idle = mask_ $ do
  requireGrant
  admitted <- openKernelPeer CameraPeer expected
  case admitted of
    Nothing -> pure (Left NoAdmittedAttachment)
    Just (fd, descriptor) -> Right <$> provide fd descriptor `onException` closeFd fd
  where
    requireGrant = stageStopRequested grant >>= \stopped -> when stopped (P.reject "RTB4 packet stopped")
    provide fd descriptor = do
      requireGrant
      held <- newMVar (Just fd)
      let submit _ frame duration = withMVar held $ \current -> case current of
            Nothing -> P.reject "RTB4 kernel lease is closed"
            Just lease -> do
              requireGrant
              result <- exchange lease descriptor frame duration
              requireGrant
              pure result
          end reason = mask_ $ do
            current <- modifyMVar held (\value -> pure (Nothing, value))
            case (reason, current) of
              (ReadComplete, Just lease) -> do
                sealKernelPeer lease `finally` closeFd lease
                pure (LeaseEnded SoftwareDrained)
              (_, Just lease) -> closeFd lease >> pure (LeaseEnded SoftwareDrainUncertain)
              (_, Nothing) -> pure (LeaseEnded SoftwareDrainUncertain)
      issueStageLease (grantedStage grant) descriptor (LeaseControl idle submit end)

runKernelBenchRead :: GuardedPlan -> FilePath -> IO ()
runKernelBenchRead plan root = withArchiveRoot root $ \archive -> do
  let directory = archive </> "bench"
  createDirectory directory 0o700
  bracket acquire (closeFd . fst) $ \(fd, descriptor) -> do
    void (runRtb4BenchPass plan realClock descriptor (\transfer ms -> exchange fd descriptor transfer (TransferMillis ms)) directory)
    sealKernelPeer fd
  where
    acquire = openKernelPeer BenchPeer (AttachmentEpoch 1) >>= maybe (P.reject "no admitted RTB4 bench peer at epoch 1") pure

withArchiveRoot :: FilePath -> (FilePath -> IO a) -> IO a
withArchiveRoot root action = do
  unless (isAbsolute root) (P.reject "RTB4 archive directory must be absolute")
  bracket (openFd root ReadOnly defaultFileFlags { directory = True, cloexec = True, nofollow = True }) closeFd $ \fd -> do
    status <- getFdStatus fd
    owner <- getEffectiveUserID
    unless (isDirectory status && fileOwner status == owner && fileMode status .&. 0o077 == 0)
      (P.reject "RTB4 archive directory is not protected")
    action ("/proc/self/fd/" ++ show fd)
