{-# LANGUAGE CApiFFI #-}
{-# LANGUAGE LambdaCase #-}
module FujiAF.Rtb4PacketAuthority
  ( ReviewedPacket, reviewedPacket, CameraBody(..)
  , OriginalProvision, SpendBoundary(..), withOriginalProvision, PacketAuthority, startPacket
  , StageGrant, grantedStage, grantedPacket, claimNextStage, completeStage, stopPacket
  , AttachmentEpoch(..), EndedAttachment(..), Retirement(..), AcceptedArchive(..), StageEvidence(..)
  , AuthorityFailure(..), PacketProgress(..)
  ) where

import Control.Concurrent.MVar (MVar, modifyMVar, modifyMVar_, newMVar)
import Control.Exception (Handler(..), IOException, bracket, catches, displayException, evaluate, finally, mask, onException, try)
import Control.Monad (unless)
import Data.Bits ((.&.), (.|.))
import Data.Unique (Unique, newUnique)
import Data.Word (Word64)
import Foreign.C.Error (throwErrnoIfMinus1)
import Foreign.C.String (CString, withCString)
import Foreign.C.Types (CInt(..), CUInt(..))
import qualified FujiAF.Broker as P
import FujiAF.BodyBStockArchive (AcceptedStockPre, PrecheckDigest, acceptedPrecheckArchive, acceptedPrecheckDigest)
import FujiAF.ReadRam (ReadArchiveId)
import FujiAF.Rtb4ReadStage
  ( LeaseEnd(..), ReadStage(..), ReadVerdict(..), SoftwareDrain(..), StageResult(..), StageVerdict(..) )
import FujiAF.Transport (hexDigest, safeIdentifier)
import System.Posix.Files (fileMode, fileOwner, getFdStatus, isDirectory)
import System.Posix.IO (closeFd, fdWrite)
import System.Posix.Types (Fd(..))
import System.Posix.Unistd (fileSynchronise)
import System.Posix.User (getEffectiveUserID)

foreign import capi unsafe "fcntl.h fcntl" dupAt :: CInt -> CInt -> CInt -> IO CInt
foreign import capi safe "fcntl.h openat" openAt :: CInt -> CString -> CInt -> CUInt -> IO CInt
foreign import capi unsafe "fcntl.h value F_DUPFD_CLOEXEC" dupCloexec :: CInt
foreign import capi unsafe "fcntl.h value O_CLOEXEC" cloexec :: CInt
foreign import capi unsafe "fcntl.h value O_CREAT" create :: CInt
foreign import capi unsafe "fcntl.h value O_EXCL" exclusive :: CInt
foreign import capi unsafe "fcntl.h value O_NOFOLLOW" noFollow :: CInt
foreign import capi unsafe "fcntl.h value O_WRONLY" writeOnly :: CInt

data CameraBody = BodyB deriving (Eq, Show)
newtype PacketDigest = PacketDigest String deriving (Eq, Show)
newtype AttemptName = AttemptName String deriving (Eq, Show)
data ReviewedPacket = ReviewedPacket !CameraBody !PacketDigest !AttemptName deriving (Eq, Show)

reviewedPacket :: CameraBody -> String -> String -> Either AuthorityFailure ReviewedPacket
reviewedPacket body digest attempt
  | hexDigest digest && safeIdentifier attempt = Right (ReviewedPacket body (PacketDigest digest) (AttemptName attempt))
  | otherwise = Left InvalidPacketBinding

data SpendBoundary = MarkerCreated | MarkerDurable deriving (Eq, Show)

data OriginalProvision = OriginalProvision
  !ReviewedPacket !(MVar (Maybe Fd)) !(SpendBoundary -> IO ()) !(StageGrant -> IO (Maybe StageEvidence))

takeSlot :: MVar (Maybe Fd) -> IO (Maybe Fd)
takeSlot slot = modifyMVar slot (\held -> pure (Nothing, held))

-- The supervisor supplies a protected slot and a nonrenewable original grant.
withOriginalProvision :: ReviewedPacket -> Fd -> (SpendBoundary -> IO ())
  -> (StageGrant -> IO (Maybe StageEvidence)) -> (OriginalProvision -> IO a) -> IO (Either AuthorityFailure a)
withOriginalProvision packet (Fd fd) checkOriginal observe action = mask $ \restore -> do
  opened <- tryIO (Fd <$> throwErrnoIfMinus1 "pin RTB4 authority directory" (dupAt fd dupCloexec 0))
  case opened of
    Left _ -> pure (Left UnprotectedSlot)
    Right pinned -> do
      inspected <- tryIO (validate pinned) `onException` closeFd pinned
      case inspected of
        Right True -> do
          slot <- newMVar (Just pinned)
          Right <$> restore (action (OriginalProvision packet slot checkOriginal observe))
            `finally` (takeSlot slot >>= mapM_ closeFd)
        _ -> closeFd pinned >> pure (Left UnprotectedSlot)
  where
    validate pinned = do
      status <- getFdStatus pinned
      owner <- getEffectiveUserID
      pure (isDirectory status && fileOwner status == owner && fileMode status .&. 0o077 == 0)

data StageGrant = StageGrant !Unique !ReviewedPacket !ReadStage deriving (Eq)

grantedStage :: StageGrant -> ReadStage
grantedStage (StageGrant _ _ stage) = stage

grantedPacket :: StageGrant -> ReviewedPacket
grantedPacket (StageGrant _ packet _) = packet

newtype AttachmentEpoch = AttachmentEpoch Word64 deriving (Eq, Show)
data Retirement = DisabledSlot !AttachmentEpoch | IsolatedDomain !AttachmentEpoch
  deriving (Eq, Show)
data EndedAttachment = CutAndDetached !AttachmentEpoch !Retirement
  deriving (Eq, Show)
data AcceptedArchive
  = AcceptedPre !AcceptedStockPre
  | AcceptedGuarded !PrecheckDigest !ReadArchiveId
  | AcceptedRestoration !PrecheckDigest !ReadArchiveId

-- Supplied by the trusted archive verifier and attachment owner, not by the operation client.
data StageEvidence = StageEvidence !StageGrant !AttachmentEpoch !StageResult !AcceptedArchive !(Maybe EndedAttachment)

data PacketState
  = Ready !ReadStage ![AttachmentEpoch]
  | Granted !StageGrant ![AttachmentEpoch]
  | Checking !StageGrant ![AttachmentEpoch]
  | Complete
  | Stopped

data PacketAuthority = PacketAuthority !ReviewedPacket !(MVar PacketState) !(StageGrant -> IO (Maybe StageEvidence))

data AuthorityFailure
  = InvalidPacketBinding | UnprotectedSlot | OriginalGrantConsumed | SpendUncertain !String
  | StageUnavailable | WrongStageGrant | NoStageEvidence | EvidenceUnavailable !String
  | UnhealthyStage | WrongAcceptedArchive | MissingAttachmentEnd | WrongOrReusedAttachment
  deriving (Eq, Show)

data PacketProgress = NextStageReady | PacketComplete deriving (Eq, Show)
data StageDecision = RejectStage !AuthorityFailure | AcceptStage !PacketState !PacketProgress

tryIO :: IO a -> IO (Either IOException a)
tryIO = try

tryAuthorityIO :: IO a -> IO (Either String a)
tryAuthorityIO io = (Right <$> io) `catches`
  [ Handler (\(failure :: IOException) -> pure (Left (displayException failure)))
  , Handler (\(P.BrokerFailure detail) -> pure (Left detail))
  ]

startPacket :: OriginalProvision -> IO (Either AuthorityFailure PacketAuthority)
startPacket (OriginalProvision packet slot checkOriginal observe) = mask $ \restore -> do
  takeSlot slot >>= \case
    Nothing -> pure (Left OriginalGrantConsumed)
    Just pinned -> do
      spent <- tryAuthorityIO (bracket (pure pinned) closeFd (restore . spend))
      case spent of
        Left failure -> pure (Left (SpendUncertain failure))
        Right () -> do
          state <- newMVar (Ready StockPre [])
          pure (Right (PacketAuthority packet state observe))
  where
    spend parent@(Fd dir) = withCString "spent" $ \name -> do
      let flags = cloexec .|. create .|. exclusive .|. noFollow .|. writeOnly
          openMarker = Fd <$> throwErrnoIfMinus1 "exclusive RTB4 packet spend" (openAt dir name flags 0o600)
          payload = case packet of
            ReviewedPacket BodyB (PacketDigest digest) (AttemptName attempt) ->
              unlines ["rtb4-packet-v1", "body=B", "sha256=" ++ digest, "attempt=" ++ attempt]
      bracket openMarker closeFd $ \marker -> do
        written <- fdWrite marker payload
        unless (written == fromIntegral (length payload)) (ioError (userError "short RTB4 spend marker"))
        checkOriginal MarkerCreated
        fileSynchronise marker
        fileSynchronise parent
        checkOriginal MarkerDurable

claimNextStage :: PacketAuthority -> IO (Either AuthorityFailure StageGrant)
claimNextStage (PacketAuthority packet state _) = modifyMVar state $ \case
  Ready stage epochs -> do
    ident <- newUnique
    let grant = StageGrant ident packet stage
    pure (Granted grant epochs, Right grant)
  other -> pure (other, Left StageUnavailable)

stopPacket :: PacketAuthority -> IO ()
stopPacket (PacketAuthority _ state _) = modifyMVar_ state (const (pure Stopped))

completeStage :: PacketAuthority -> StageGrant -> IO (Either AuthorityFailure PacketProgress)
completeStage authority@(PacketAuthority _ state observe) grant = mask $ \restore -> do
  claimed <- modifyMVar state $ \case
    Granted original epochs | original == grant -> pure (Checking original epochs, Just epochs)
    Complete -> pure (Complete, Nothing)
    _ -> pure (Stopped, Nothing)
  case claimed of
    Nothing -> pure (Left WrongStageGrant)
    Just epochs -> do
      decision <- restore (validate epochs) `onException` stopPacket authority
      modifyMVar state $ \case
        Checking original _ | original == grant -> case decision of
          RejectStage failure -> pure (Stopped, Left failure)
          AcceptStage next progress -> pure (next, Right progress)
        other -> pure (other, Left StageUnavailable)
  where
    validate epochs = do
      observed <- tryAuthorityIO (observe grant)
      evaluate $ case observed of
        Left failure -> RejectStage (EvidenceUnavailable failure)
        Right Nothing -> RejectStage NoStageEvidence
        Right (Just evidence) -> case nextStage grant epochs evidence of
          Left failure -> RejectStage failure
          Right (next, progress) -> AcceptStage next progress

nextStage :: StageGrant -> [AttachmentEpoch] -> StageEvidence
  -> Either AuthorityFailure (PacketState, PacketProgress)
nextStage grant epochs (StageEvidence witnessed attached result archive ended) = do
  unless (witnessed == grant) (Left WrongStageGrant)
  closure <- maybe (Left MissingAttachmentEnd) Right ended
  case closure of
    CutAndDetached detached retirement -> do
      let proofEpoch = case retirement of DisabledSlot retired -> retired; IsolatedDomain isolated -> isolated
      unless (attached == detached && attached == proofEpoch && attached `notElem` epochs) (Left WrongOrReusedAttachment)
  let current = grantedStage grant
      expectedCount = case current of GuardedRtb4 _ -> 71; _ -> 20
  captured <- case result of
    StageFinished stage (NormalVerdict (ArchiveCaptured count identity)) (LeaseEnded SoftwareDrained)
      | stage == current && count == expectedCount -> Right identity
    _ -> Left UnhealthyStage
  let proceed stage = Right (Ready stage (attached : epochs), NextStageReady)
  case (current, archive) of
    (StockPre, AcceptedPre pre) | acceptedPrecheckArchive pre == captured -> proceed (GuardedRtb4 (acceptedPrecheckDigest pre))
    (GuardedRtb4 pre, AcceptedGuarded checked identity) | checked == pre && identity == captured -> proceed (StockPost pre)
    (StockPost pre, AcceptedRestoration checked identity) | checked == pre && identity == captured -> Right (Complete, PacketComplete)
    _ -> Left WrongAcceptedArchive
