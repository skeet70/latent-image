{-# LANGUAGE LambdaCase #-}
module FujiAF.Rtb4Supervisor
  ( StockFiles(..), GuardedFiles(..), PacketFiles(..), PreparedPacket, preparePacketInputs, LegReadiness(..)
  , ClosureWitness(..), OperatorLeg(..), runSupervisedPacket
  ) where

import Control.Concurrent (MVar, forkFinally, forkIO, forkIOWithUnmask, killThread, newEmptyMVar, putMVar, readMVar,
  threadDelay, tryPutMVar, tryReadMVar)
import Control.Exception (bracket, bracket_, displayException, finally, mask, onException, throwIO)
import Control.Monad (unless, void)
import Data.Bits ((.&.))
import Data.IORef (IORef, newIORef, readIORef, writeIORef)
import FujiAF.BodyBStockArchive
  ( StockReference, acceptStockCapture, acceptStockRestoration, acceptedPrecheckDigest, loadStockReference
  , stockReferencePlan )
import qualified FujiAF.Broker as P
import FujiAF.Rtb4CutGuard
import FujiAF.Rtb4KernelLease (acquireKernelStageLease)
import FujiAF.Rtb4PacketAuthority
import FujiAF.Rtb4ReadStage
import FujiAF.Rtb4XhciOwner
import FujiAF.Transport (realClock)
import Replacement.RootTask.Rtb4Archive (ReviewedGuardedImage, acceptedGuardedArchive, prepareReviewedGuardedImage)
import System.FilePath ((</>), isAbsolute)
import System.Posix.Files (fileMode, fileOwner, getFdStatus, isDirectory)
import System.Posix.IO (OpenFileFlags(..), OpenMode(ReadOnly), closeFd, defaultFileFlags, openFd)
import System.Posix.Types (Fd)
import System.Posix.User (getEffectiveUserID)

data StockFiles = StockFiles { stockPlanFile :: !FilePath, stockManifestFile :: !FilePath }
data GuardedFiles = GuardedFiles
  { guardedPlanFile :: !FilePath, guardedStageFile :: !FilePath, guardedBootFile :: !FilePath, guardedSystemFile :: !FilePath }
data PacketFiles = PacketFiles !StockFiles !GuardedFiles !FilePath
data PreparedPacket = PreparedPacket !StockReference !GuardedPlan !ReviewedGuardedImage !FilePath

preparePacketInputs :: PacketFiles -> IO PreparedPacket
preparePacketInputs (PacketFiles stock guarded root) =
  PreparedPacket <$> loadStockReference (stockPlanFile stock) (stockManifestFile stock)
    <*> loadGuardedPlan (guardedPlanFile guarded)
    <*> prepareReviewedGuardedImage (guardedStageFile guarded) (guardedBootFile guarded) (guardedSystemFile guarded)
    <*> pure root

data LegReadiness = OriginalAttachmentPresented | LegRefused deriving (Eq, Show)

data ClosureWitness = ClosureWitness !StageGrant !AttachmentEpoch !ClosureTiming

data OperatorLeg = OperatorLeg
  { poweredWindow :: !CutWindow
  , closureDeadline :: !BootTime
  , permitOnAndAwaitAttachment :: CutGuard -> IO LegReadiness
  , requestOperatorCut :: CutCause -> IO ()
  , decideIdleFreeze :: IdleWindow -> IO IdleDecision
  , awaitClosureWitness :: IO (Maybe ClosureWitness)
  }

runSupervisedPacket :: ReviewedPacket -> Fd -> (SpendBoundary -> IO ()) -> XhciOwner -> PreparedPacket
  -> (StageGrant -> AttachmentEpoch -> IO (Maybe OperatorLeg)) -> IO (Either AuthorityFailure PacketProgress)
runSupervisedPacket reviewed slot checkOriginal controller (PreparedPacket stock guarded image root) prepareOperator = withArchiveRoot root $ \archiveRoot -> do
  baseline <- newIORef Nothing
  chosen <- newIORef Nothing
  let resolve grant = readIORef chosen >>= \case
        Just (current, route) | grant == current -> pure (Just route)
        _ -> pure Nothing
      stageFiles StockPre = do
        let verify path = do
              accepted <- acceptStockCapture stock path
              writeIORef baseline (Just accepted)
              pure (Just (AcceptedPre accepted))
        pure (stockPrePlan (stockReferencePlan stock), archives "stock-pre", verify)
      stageFiles stage = readIORef baseline >>= \case
        Just accepted -> case stage of
          GuardedRtb4 _ ->
            pure (guardedStagePlan accepted guarded, archives "guarded",
              fmap (Just . AcceptedGuarded (acceptedPrecheckDigest accepted)) . acceptedGuardedArchive image)
          StockPost _ ->
            pure (stockPostPlan accepted (stockReferencePlan stock), archives "stock-post",
              fmap (Just . AcceptedRestoration) . acceptStockRestoration stock accepted)
        Nothing -> P.reject "RTB4 supervisor has no accepted stock baseline"
      archives leg = StageArchives (archiveRoot </> (leg ++ "-normal")) (archiveRoot </> (leg ++ "-freeze"))
      loop authority epoch = claimNextStage authority >>= \case
        Left failure -> pure (Left failure)
        Right grant -> do
          (plan, paths, verify) <- stageFiles (grantedStage grant)
          let expected = AttachmentEpoch epoch
          prepareOperator grant expected >>= \case
            Nothing -> stopPacket authority >> pure (Left NoStageRoute)
            Just leg -> do
              result <- runLeg controller authority grant expected plan paths verify leg chosen
              case result of
                Right NextStageReady -> loop authority (epoch + 1)
                other -> pure other
  result <- withOriginalProvision reviewed slot checkOriginal resolve $ \provision -> startPacket provision >>= \case
    Left failure -> pure (Left failure)
    Right authority -> loop authority 1
  pure (result >>= id)

runLeg :: XhciOwner -> PacketAuthority -> StageGrant -> AttachmentEpoch -> StagePlan -> StageArchives
  -> (FilePath -> IO (Maybe AcceptedArchive)) -> OperatorLeg -> IORefRoute -> IO (Either AuthorityFailure PacketProgress)
runLeg controller authority grant epoch plan paths verify leg chosen =
  withCutGuard hostBootTime (poweredWindow leg) (ownerCutSource controller) grant epoch $ \cut -> mask $ \restore -> do
    notice <- newEmptyMVar
    let request cause = requestOperatorCut leg cause `onException` (abortCut cut >> stopPacket authority)
        notify = (do
          cause <- awaitCut cut
          delivery <- case cause of
            ExchangeSealed -> deliverCutNotice hostBootTime (request cause)
            _ -> stopPacket authority >> request cause >> pure Nothing
          putMVar notice delivery) `finally` void (tryPutMVar notice Nothing)
        available = do
          cutIssued <- cutPending cut
          stopped <- stageStopRequested grant
          pure (not cutIssued && not stopped)
        acquire current = do
          allowed <- available
          if not allowed || current /= grant then pure (Left NoAdmittedAttachment) else do
            armOwnerEpoch controller epoch
            armed <- available
            ready <- if armed then permitOnAndAwaitAttachment leg cut else pure LegRefused
            active <- available
            if ready /= OriginalAttachmentPresented || not active then pure (Left NoAdmittedAttachment) else
              fmap (fmap (\lease -> AdmittedStage epoch lease (closeLeg controller cut grant epoch leg notice)))
                (acquireKernelStageLease grant epoch (decideIdleFreeze leg))
        verifyWhileRetired path = verify path >>= \case
          Nothing -> pure Nothing
          accepted -> controllerRetirement controller >>= \case
            RetirementMatched current | current == epoch -> pure accepted
            _ -> abortCut cut >> pure Nothing
        route = StageRoute plan realClock paths acquire verifyWhileRetired
        revoke = abortCut cut >> awaitRevocation cut
    _ <- forkIOWithUnmask (\unmask -> unmask notify)
    bracket_ (writeIORef chosen (Just (grant, route))) (writeIORef chosen Nothing) $ do
      result <- restore (completeStage authority grant) `onException` void revoke
      case result of
        Right _ -> pure result
        Left _ -> revoke >>= \case
          Right () -> pure result
          Left failure -> pure (Left (EvidenceUnavailable ("RTB4 controller revocation failed: " ++ displayException failure)))

type IORefRoute = IORef (Maybe (StageGrant, StageRoute))

closeLeg :: XhciOwner -> CutGuard -> StageGrant -> AttachmentEpoch -> OperatorLeg
  -> MVar (Maybe DeliveredCutNotice) -> IO (Maybe EndedAttachment)
closeLeg controller cut grant epoch leg notice = awaitCut cut >>= \case
  ExchangeSealed -> maybe Nothing id <$> beforeClosure grant (closureDeadline leg) confirm
  _ -> pure Nothing
  where
    confirm = readMVar notice >>= \case
      Nothing -> pure Nothing
      Just delivery -> awaitClosureWitness leg >>= \case
        Just (ClosureWitness witnessedGrant witnessedEpoch timing)
          | witnessedGrant == grant && witnessedEpoch == epoch -> do
              now <- hostBootTime
              if now < closureDeadline leg && witnessedClosureInOrder (poweredWindow leg) delivery now timing
                then retire else pure Nothing
        _ -> pure Nothing
    retire = do
      status <- controllerRetirement controller
      now <- hostBootTime
      stopped <- stageStopRequested grant
      if stopped || now >= closureDeadline leg then pure Nothing else case status of
        RetirementMatched current | current == epoch -> pure (Just (CutAndDetached epoch (DisabledSlot epoch)))
        RetirementPending current | current == epoch -> threadDelay 20000 >> retire
        _ -> pure Nothing

beforeClosure :: StageGrant -> BootTime -> IO a -> IO (Maybe a)
beforeClosure grant deadline action = do
  result <- newEmptyMVar
  let wait = do
        stopped <- stageStopRequested grant
        if stopped then pure Nothing else do
          now <- hostBootTime
          if now >= deadline then pure Nothing else tryReadMVar result >>= \case
            Nothing -> threadDelay 20000 >> wait
            Just outcome -> Just <$> either throwIO pure outcome
  bracket (forkFinally action (putMVar result)) (void . forkIO . killThread) (const wait)

withArchiveRoot :: FilePath -> (FilePath -> IO a) -> IO a
withArchiveRoot root action = do
  unless (isAbsolute root) (P.reject "RTB4 archive directory must be absolute")
  bracket (openFd root ReadOnly defaultFileFlags { directory = True, cloexec = True, nofollow = True }) closeFd $ \fd -> do
    status <- getFdStatus fd
    owner <- getEffectiveUserID
    unless (isDirectory status && fileOwner status == owner && fileMode status .&. 0o077 == 0)
      (P.reject "RTB4 archive directory is not protected")
    action ("/proc/self/fd/" ++ show fd)
