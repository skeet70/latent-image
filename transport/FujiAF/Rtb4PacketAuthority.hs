{-# LANGUAGE CApiFFI #-}
{-# LANGUAGE LambdaCase #-}
module FujiAF.Rtb4PacketAuthority
  ( ReviewedPacket, reviewedPacket, CameraBody(..)
  , OriginalProvision, SpendBoundary(..), withOriginalProvision, PacketAuthority, startPacket
  , StageGrant, grantedStage, grantedPacket, stageStopRequested, awaitStageStop, claimNextStage, completeStage, stopPacket
  , AttachmentEpoch(..), EndedAttachment(..), Retirement(..), AcceptedArchive(..), StageRoute(..), AdmittedStage(..)
  , AuthorityFailure(..), PacketProgress(..)
  ) where

import Control.Concurrent.MVar (MVar, isEmptyMVar, modifyMVar, modifyMVar_, newEmptyMVar, newMVar, readMVar, tryPutMVar)
import Control.Exception (Handler(..), IOException, bracket, catches, displayException, evaluate, finally, mask, onException, try)
import Control.Monad (unless, void, when)
import Data.Bits ((.&.), (.|.))
import Data.Either (isLeft)
import Data.Unique (Unique, newUnique)
import Data.Word (Word64)
import Foreign.C.Error (throwErrnoIfMinus1)
import Foreign.C.String (CString, withCString)
import Foreign.C.Types (CInt(..), CUInt(..))
import qualified FujiAF.Broker as P
import FujiAF.BodyBStockArchive
  ( AcceptedStockPre, AcceptedStockRestoration, PrecheckDigest, acceptedPrecheckArchive
  , acceptedPrecheckDigest, acceptedRestorationBinding )
import FujiAF.ReadRam (JournalDigest(..), OutgoingDigest(..), ReadArchiveId(..))
import FujiAF.Rtb4ReadStage
  ( LeaseEnd(..), LeaseRefusal, ReadStage(..), ReadVerdict(..), SoftwareDrain(..)
  , StageArchives(..), StageLease, StageOwner(..), StagePlan, StageResult(..), StageVerdict(..)
  , abortUnusedLease, fenceLease, runReadStage, stagePlanIdentity )
import FujiAF.Transport (Clock, hexDigest, safeIdentifier)
import Replacement.RootTask.Rtb4Archive (AcceptedGuardedArchive, guardedArchiveDigests)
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
  !ReviewedPacket !(MVar ProvisionState) !(SpendBoundary -> IO ()) !(StageGrant -> IO (Maybe StageRoute))

data ProvisionState = Unspent !Fd | Spent | Issued !PacketAuthority | Released

takeSlot :: MVar ProvisionState -> IO (Maybe Fd)
takeSlot slot = modifyMVar slot $ \case
  Unspent pinned -> pure (Spent, Just pinned)
  state -> pure (state, Nothing)

releaseProvision :: MVar ProvisionState -> IO ()
releaseProvision slot = modifyMVar slot (\held -> pure (Released, held)) >>= \case
  Unspent pinned -> closeFd pinned
  Issued authority -> stopPacket authority
  _ -> pure ()

-- The supervisor supplies a protected slot and a nonrenewable original grant.
withOriginalProvision :: ReviewedPacket -> Fd -> (SpendBoundary -> IO ())
  -> (StageGrant -> IO (Maybe StageRoute)) -> (OriginalProvision -> IO a) -> IO (Either AuthorityFailure a)
withOriginalProvision packet (Fd fd) checkOriginal route action = mask $ \restore -> do
  opened <- tryIO (Fd <$> throwErrnoIfMinus1 "pin RTB4 authority directory" (dupAt fd dupCloexec 0))
  case opened of
    Left _ -> pure (Left UnprotectedSlot)
    Right pinned -> do
      inspected <- tryIO (validate pinned) `onException` closeFd pinned
      case inspected of
        Right True -> do
          slot <- newMVar (Unspent pinned)
          Right <$> restore (action (OriginalProvision packet slot checkOriginal route))
            `finally` releaseProvision slot
        _ -> closeFd pinned >> pure (Left UnprotectedSlot)
  where
    validate pinned = do
      status <- getFdStatus pinned
      owner <- getEffectiveUserID
      pure (isDirectory status && fileOwner status == owner && fileMode status .&. 0o077 == 0)

data StageGrant = StageGrant !Unique !ReviewedPacket !ReadStage !(MVar ()) deriving (Eq)

grantedStage :: StageGrant -> ReadStage
grantedStage (StageGrant _ _ stage _) = stage

grantedPacket :: StageGrant -> ReviewedPacket
grantedPacket (StageGrant _ packet _ _) = packet

stageStopRequested :: StageGrant -> IO Bool
stageStopRequested (StageGrant _ _ _ stopped) = not <$> isEmptyMVar stopped

awaitStageStop :: StageGrant -> IO ()
awaitStageStop (StageGrant _ _ _ stopped) = readMVar stopped

notifyStageStop :: StageGrant -> IO ()
notifyStageStop (StageGrant _ _ _ stopped) = void (tryPutMVar stopped ())

newtype AttachmentEpoch = AttachmentEpoch Word64 deriving (Eq, Show)
data Retirement = DisabledSlot !AttachmentEpoch | IsolatedDomain !AttachmentEpoch
  deriving (Eq, Show)
data EndedAttachment = CutAndDetached !AttachmentEpoch !Retirement
  deriving (Eq, Show)
data AcceptedArchive
  = AcceptedPre !AcceptedStockPre
  | AcceptedGuarded !PrecheckDigest !AcceptedGuardedArchive
  | AcceptedRestoration !AcceptedStockRestoration

-- Acquisition and submit must serialize with the owner's independent revocation gate.
data StageRoute = StageRoute !StagePlan !Clock !StageArchives
  !(StageGrant -> IO (Either LeaseRefusal AdmittedStage)) !(FilePath -> IO (Maybe AcceptedArchive))

-- The owner observes cut and closure independently of the reader.
data AdmittedStage = AdmittedStage !AttachmentEpoch !StageLease !(IO (Maybe EndedAttachment))

data PacketState
  = Ready !ReadStage ![AttachmentEpoch]
  | Granted !StageGrant ![AttachmentEpoch]
  | Checking !StageGrant ![AttachmentEpoch]
  | Complete
  | Stopped

data PacketAuthority = PacketAuthority !ReviewedPacket !(MVar PacketState) !(StageGrant -> IO (Maybe StageRoute))

data AuthorityFailure
  = InvalidPacketBinding | UnprotectedSlot | OriginalGrantConsumed | SpendUncertain !String
  | StageUnavailable | WrongStageGrant | NoStageRoute | EvidenceUnavailable !String
  | AttachmentNotAdmitted !LeaseRefusal | UnhealthyStage | WrongAcceptedArchive
  | MissingAttachmentEnd | WrongOrReusedAttachment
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
startPacket (OriginalProvision packet slot checkOriginal route) = mask $ \restore -> do
  takeSlot slot >>= \case
    Nothing -> pure (Left OriginalGrantConsumed)
    Just pinned -> do
      spent <- tryAuthorityIO (bracket (pure pinned) closeFd (restore . spend))
      case spent of
        Left failure -> pure (Left (SpendUncertain failure))
        Right () -> do
          state <- newMVar (Ready StockPre [])
          let authority = PacketAuthority packet state route
          modifyMVar slot $ \case
            Spent -> pure (Issued authority, Right authority)
            current -> pure (current, Left OriginalGrantConsumed)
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
    stopped <- newEmptyMVar
    let grant = StageGrant ident packet stage stopped
    pure (Granted grant epochs, Right grant)
  other -> pure (other, Left StageUnavailable)

stopPacket :: PacketAuthority -> IO ()
stopPacket (PacketAuthority _ state _) = modifyMVar_ state stopState

stopState :: PacketState -> IO PacketState
stopState current = do
  case current of
    Granted grant _ -> notifyStageStop grant
    Checking grant _ -> notifyStageStop grant
    _ -> pure ()
  pure Stopped

completeStage :: PacketAuthority -> StageGrant -> IO (Either AuthorityFailure PacketProgress)
completeStage authority@(PacketAuthority _ state route) grant = mask $ \restore -> do
  claimed <- modifyMVar state $ \case
    Granted original epochs | original == grant -> pure (Checking original epochs, Just epochs)
    Complete -> pure (Complete, Nothing)
    other -> (, Nothing) <$> stopState other
  case claimed of
    Nothing -> pure (Left WrongStageGrant)
    Just epochs -> do
      decision <- restore (validate epochs) `onException` stopPacket authority
      modifyMVar state $ \case
        current@(Checking original _) | original == grant -> case decision of
          RejectStage failure -> (, Left failure) <$> stopState current
          AcceptStage next progress -> pure (next, Right progress)
        other -> pure (other, Left StageUnavailable)
  where
    validate epochs = do
      observed <- tryAuthorityIO $ do
        stopped <- stageStopRequested grant
        if stopped then pure (Left StageUnavailable) else route grant >>= \case
          Nothing -> pure (Left NoStageRoute)
          Just supplied -> executeStage grant epochs supplied
      evaluate $ case observed of
        Left failure -> RejectStage (EvidenceUnavailable failure)
        Right (Left failure) -> RejectStage failure
        Right (Right (next, progress)) -> AcceptStage next progress

executeStage :: StageGrant -> [AttachmentEpoch] -> StageRoute -> IO (Either AuthorityFailure (PacketState, PacketProgress))
executeStage grant epochs (StageRoute plan clock archives acquire verify)
  | stagePlanIdentity plan /= grantedStage grant = pure (Left WrongStageGrant)
  | otherwise = do
      capture <- mask $ \restore -> do
        stopped <- stageStopRequested grant
        if stopped then pure (Left StageUnavailable) else acquire grant >>= \case
          Left refusal -> pure (Left (AttachmentNotAdmitted refusal))
          Right (AdmittedStage attached issued close) -> do
            let signal = notifyStageStop grant
                lease = fenceLease (stageStopRequested grant) signal issued
                run = do
                  revoked <- stageStopRequested grant
                  if revoked || attached `elem` epochs
                    then abortUnusedLease lease >> pure (Left (if revoked then StageUnavailable else WrongOrReusedAttachment))
                    else Right <$> runReadStage (StageOwner (\_ -> pure (Right lease))) plan clock archives
            result <- restore run `onException` ((signal >> abortUnusedLease lease) `finally` void close)
            let checked = checkReadCapture (grantedStage grant) <$> result
            when (either (const True) isLeft checked) signal
            ended <- close
            pure $ do
              identity <- checked
              checkAttachmentEnd attached ended
              (attached,) <$> identity
      case capture of
        Left failure -> pure (Left failure)
        Right (attached, captured) -> do
          stopped <- stageStopRequested grant
          if stopped then pure (Left StageUnavailable) else do
            accepted <- verify (normalArchive archives)
            pure (nextStage (grantedStage grant) (attached : epochs) captured accepted)

checkAttachmentEnd :: AttachmentEpoch -> Maybe EndedAttachment -> Either AuthorityFailure ()
checkAttachmentEnd attached ended = do
  closure <- maybe (Left MissingAttachmentEnd) Right ended
  case closure of
    CutAndDetached detached retirement -> do
      let proofEpoch = case retirement of DisabledSlot retired -> retired; IsolatedDomain isolated -> isolated
      unless (attached == detached && attached == proofEpoch) (Left WrongOrReusedAttachment)

checkReadCapture :: ReadStage -> StageResult -> Either AuthorityFailure ReadArchiveId
checkReadCapture current result =
  case result of
    StageFinished stage (NormalVerdict (ArchiveCaptured count identity)) (LeaseEnded SoftwareDrained)
      | stage == current && count == expectedCount -> Right identity
    _ -> Left UnhealthyStage
  where
    expectedCount = case current of GuardedRtb4 _ -> 71; _ -> 20

nextStage :: ReadStage -> [AttachmentEpoch] -> ReadArchiveId -> Maybe AcceptedArchive
  -> Either AuthorityFailure (PacketState, PacketProgress)
nextStage current epochs captured archive = case (current, archive) of
  (StockPre, Just (AcceptedPre pre)) | acceptedPrecheckArchive pre == captured -> proceed (GuardedRtb4 (acceptedPrecheckDigest pre))
  (GuardedRtb4 pre, Just (AcceptedGuarded checked identity))
    | checked == pre && matchesGuardedArchive captured identity -> proceed (StockPost pre)
  (StockPost pre, Just (AcceptedRestoration checked)) | acceptedRestorationBinding checked == (pre, captured) -> Right (Complete, PacketComplete)
  _ -> Left WrongAcceptedArchive
  where
    proceed stage = Right (Ready stage epochs, NextStageReady)

matchesGuardedArchive :: ReadArchiveId -> AcceptedGuardedArchive -> Bool
matchesGuardedArchive (ReadArchiveId (JournalDigest journal) (OutgoingDigest outgoing)) proof =
  guardedArchiveDigests proof == (journal, outgoing)
