{-# LANGUAGE LambdaCase #-}
{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import Control.Concurrent (forkFinally, newEmptyMVar, putMVar, readMVar, takeMVar, throwTo, tryPutMVar)
import Control.Exception (AsyncException(ThreadKilled), IOException, bracket, finally, fromException, throwIO, try)
import Control.Monad ((>=>), forM_, unless, void, when)
import qualified Data.Aeson as J
import qualified Data.Aeson.KeyMap as K
import Data.Bits (xor)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.Either (lefts, rights)
import Data.IORef (atomicModifyIORef', modifyIORef', newIORef, readIORef, writeIORef)
import Data.Word (Word8, Word64)
import FujiAF.BodyBStockArchive
  ( acceptStockCapture, acceptStockRestoration, acceptedPrecheckDigest, acceptedStockPre, loadStockReference
  , precheckDigest, stockReferencePlan )
import qualified FujiAF.Broker as P
import FujiAF.ReadRam (ramCaptureName)
import qualified FujiAF.Rtb4CutGuard as Cut
import qualified FujiAF.Rtb4PacketAuthority as A
import qualified FujiAF.Rtb4ReadStage as R
import qualified FujiAF.Rtb4Supervisor as S
import FujiAF.StoredGate (openReplyTail)
import FujiAF.Transport (Clock(..), Descriptors(..))
import Replacement.RootTask.Rtb4Archive
  (acceptedGuardedArchive, guardedFreezeReport, prepareReviewedGuardedImage, readGuardedRtb4Image)
import System.Directory (copyFile, doesPathExist, getTemporaryDirectory, listDirectory, removeDirectoryRecursive, renameFile)
import System.Environment (getArgs, lookupEnv)
import System.FilePath ((</>))
import System.IO.Unsafe (unsafeInterleaveIO)
import qualified System.Posix.Directory as D
import System.Posix.IO (OpenFileFlags(..), OpenMode(..), closeFd, defaultFileFlags, dupTo, openFd)
import System.Posix.Temp (mkdtemp)
import System.Posix.Types (Fd)
import System.Timeout (timeout)
import Text.Read (readMaybe)

check :: String -> Bool -> IO ()
check label ok = unless ok (fail label)

right :: Show e => Either e a -> IO a
right = either (fail . show) pure

failed :: Eq e => e -> Either e a -> Bool
failed wanted = either (== wanted) (const False)

uncertainSpend :: Either A.AuthorityFailure a -> Bool
uncertainSpend (Left A.SpendUncertain{}) = True
uncertainSpend _ = False

packet :: String -> IO A.ReviewedPacket
packet = right . A.reviewedPacket A.BodyB (replicate 64 'b')

openSlot :: FilePath -> IO Fd
openSlot path = openFd path ReadOnly defaultFileFlags {directory=True,cloexec=True,nofollow=True}

slot :: FilePath -> (Fd -> IO a) -> IO a
slot path = bracket (D.createDirectory path 0o700 >> openSlot path) closeFd

withPacket :: A.ReviewedPacket -> Fd -> (A.StageGrant -> IO (Maybe A.StageRoute))
  -> (A.PacketAuthority -> IO a) -> IO a
withPacket reviewed fd observe work = right =<< A.withOriginalProvision reviewed fd (const (pure ())) observe
  (\initial -> A.startPacket initial >>= right >>= work)

spendControls :: FilePath -> IO ()
spendControls root = do
  reviewed <- packet "camera-packet-1"
  let neverObserve _ = fail "no stage has completed"
      inert = const (pure ())
      racePath = root </> "concurrent"
  slot racePath $ \fd -> do
    right =<< A.withOriginalProvision reviewed fd inert neverObserve (\first ->
      right =<< A.withOriginalProvision reviewed fd inert neverObserve (\second -> do
        start <- newEmptyMVar
        done <- mapM (\provision -> do
          reply <- newEmptyMVar
          _ <- forkFinally (readMVar start >> A.startPacket provision) (putMVar reply)
          pure reply) [first,second]
        putMVar start ()
        attempts <- mapM (takeMVar >=> either throwIO pure) done
        check "one filesystem spend wins across provision handles"
          (length (rights attempts) == 1 && all (uncertainSpend . Left) (lefts attempts))
        owner <- case rights attempts of
          [winner] -> pure winner
          _ -> fail "expected one issuer"
        marker <- readFile (racePath </> "spent")
        check "the spend marker records the reviewed attempt" (lines marker ==
          ["rtb4-packet-v1", "body=B", "sha256=" ++ replicate 64 'b', "attempt=camera-packet-1"])
        grant <- A.claimNextStage owner >>= right
        check "the original issuer returns only the first stage" (A.grantedStage grant == R.StockPre && A.grantedPacket grant == reviewed)
        A.claimNextStage owner >>= check "a lost grant acknowledgement cannot issue a retry" . failed A.StageUnavailable
        A.startPacket first >>= check "first original grant cannot be reused" . failed A.OriginalGrantConsumed
        A.startPacket second >>= check "second original grant cannot be reused" . failed A.OriginalGrantConsumed))

  forM_ [(A.MarkerCreated,"before-sync"), (A.MarkerDurable,"after-sync")] $ \(cut, label) -> do
    let path = root </> label
    slot path $ \fd -> do
      let interrupt boundary = when (boundary == cut) (ioError (userError "original epoch lost"))
      right =<< A.withOriginalProvision reviewed fd interrupt neverObserve (\provision -> do
        A.startPacket provision >>= check "interruption never yields an issuer" . uncertainSpend
        renameFile (path </> "spent") (path </> "displaced-by-test")
        A.startPacket provision >>= check "a rolled-back marker does not renew the original grant" . failed A.OriginalGrantConsumed)

  let absentPath = root </> "issuer-gone"
  slot absentPath $ \fd -> do
    expired <- A.withOriginalProvision reviewed fd inert neverObserve pure >>= right
    A.startPacket expired >>= check "an abandoned original cannot be recovered from an unused slot" . failed A.OriginalGrantConsumed
    check "abandonment did not need a durable spend" . not =<< doesPathExist (absentPath </> "spent")

  let await label action = timeout 2000000 action >>= maybe (fail label) pure
      issuedPath = root </> "issued-owner-left"
  slot issuedPath $ \fd -> do
    (owner, grant) <- right =<< A.withOriginalProvision reviewed fd inert neverObserve (\provision -> do
      owner <- A.startPacket provision >>= right
      grant <- A.claimNextStage owner >>= right
      pure (owner, grant))
    await "scope exit must stop an outstanding grant" (A.awaitStageStop grant)
    A.completeStage owner grant >>= check "an escaped grant cannot start its reader" . failed A.WrongStageGrant
    A.claimNextStage owner >>= check "an escaped authority cannot grant a stage" . failed A.StageUnavailable
    check "scope exit does not undo the durable spend" =<< doesPathExist (issuedPath </> "spent")

  let spendingPath = root </> "owner-left-during-spend"
  slot spendingPath $ \fd -> do
    synced <- newEmptyMVar
    release <- newEmptyMVar
    result <- newEmptyMVar
    let pause boundary = when (boundary == A.MarkerDurable) (putMVar synced () >> takeMVar release)
    (right =<< A.withOriginalProvision reviewed fd pause neverObserve (\provision -> do
      void (forkFinally (A.startPacket provision) (putMVar result))
      await "spend must reach durable publication" (takeMVar synced))) `finally` putMVar release ()
    late <- await "late spend result" (takeMVar result) >>= either throwIO pure
    check "a finish after scope exit cannot mint authority" (failed A.OriginalGrantConsumed late)
    check "late spend does not remove its marker" =<< doesPathExist (spendingPath </> "spent")

  let intended = root </> "original-slot"
      replacement = root </> "reused-descriptor"
  slot intended $ \fd -> slot replacement $ \other -> do
    right =<< A.withOriginalProvision reviewed fd inert neverObserve (\provision -> do
      void (dupTo other fd)
      void (A.startPacket provision >>= right))
    check "spend stays on the original directory object" =<< doesPathExist (intended </> "spent")
    check "reused descriptor cannot redirect the spend" . not =<< doesPathExist (replacement </> "spent")

fixtureClock :: Word64 -> IO Clock
fixtureClock start = do
  tick <- newIORef start
  pure (TimedClock (atomicModifyIORef' tick (\now -> (now + 1000000, now))) (const (pure ())))

descriptor :: Descriptors
descriptor = Descriptors 1 0 0 255 0 0 0x81 2 512 512 0 1 []

fixtureLease :: FilePath -> FilePath -> R.ReadStage -> (R.IdleWindow -> IO R.IdleDecision)
  -> (R.EndLease -> IO R.LeaseEnd) -> IO R.StageLease
fixtureLease stock guardedRam stage claim end = do
  reply <- newIORef []
  let word :: [Word8] -> Int
      word bytes = sum [fromIntegral b * 256^i | (i,b) <- zip [0::Int .. 3] bytes]
      le32 :: Int -> [Word8]
      le32 n = [fromIntegral ((n `div` 256^i) `mod` 256) | i <- [0::Int .. 3]]
      set bytes len = writeIORef reply bytes >> pure (len, [])
      ramDirectory = case stage of
        R.GuardedRtb4 _ -> guardedRam
        _ -> stock </> "ram"
      request frame
        | frame == P.identityPacket = pure ([0,0,0x15,0] ++ replicate 12 0 ++ [88,0,45,0,77,0,49,0] ++ replicate 104 0)
        | take 4 frame == [2,0,0x1a,0] = do
            config <- B.unpack <$> B.readFile (stock </> "config-000000.bin")
            pure (concatMap le32 [0x1a0002,0,0,0,2,1,0,0,256] ++ config)
        | take 4 frame == [1,0,0x20,0] = do
            let address = word (take 4 (drop 28 frame))
                size = word (drop 32 frame)
            bytes <- B.unpack <$> B.readFile (ramDirectory </> (ramCaptureName 0 address ++ ".bin"))
            pure (concatMap le32 [0x200001,0,0,0,2,0,0,address,size] ++ bytes)
        | otherwise = fail "unexpected read frame"
      transfer _ requestTransfer _ = case requestTransfer of
        P.ControlWrite 0x43 0 0 0 bytes -> case bytes of
          0xc0:_ -> set ([0x61,0x2b] ++ openReplyTail) (length bytes)
          0xc4:_ -> set [0x61,0x2b] (length bytes)
          _ -> pure (length bytes, [])
        P.BulkOut _ frame -> request frame >>= \bytes -> set bytes (length frame)
        P.BulkIn _ count -> do
          bytes <- readIORef reply
          check "read fixture reply size matches request" (length bytes == count)
          pure (count, bytes)
        _ -> fail "unexpected transfer in read fixture"
  R.issueStageLease stage descriptor (R.LeaseControl claim transfer end)

completeNormally :: R.IdleWindow -> IO R.IdleDecision
completeNormally R.BeforeNormal = pure R.BeginNormal
completeNormally R.AfterNormal = pure R.CompleteNormal

data GuardedFixture = GuardedFixture
  { guardPlanPath :: FilePath
  , guardStagedPath :: FilePath
  , guardBootPath :: FilePath
  , guardSystemPath :: FilePath
  , guardRamPath :: FilePath
  }

freezeControls :: FilePath -> FilePath -> FilePath -> FilePath -> String -> FilePath -> GuardedFixture -> IO ()
freezeControls root stockPlan manifest receipt hash stockPath fixture = do
  digest <- right (precheckDigest hash)
  pre <- acceptedStockPre stockPlan manifest receipt digest stockPath
  guarded <- R.loadGuardedPlan (guardPlanPath fixture)
  let plan = R.guardedStagePlan pre guarded
      normal = root </> "never-normal"
      frozen = root </> "guarded-freeze"
      journalPath = frozen </> "journal.v1"
      staged = guardStagedPath fixture
      boot = guardBootPath fixture
      sys = guardSystemPath fixture
      claim R.BeforeNormal = pure R.BeginFreeze
      claim R.AfterNormal = fail "freeze must not follow a normal capture"
      end reason = do
        check "freeze ends without a normal close grant" (reason == R.ReadAborted)
        pure (R.LeaseEnded R.SoftwareDrained)
  clock <- fixtureClock 2000000000
  let candidate = R.stagePlanIdentity plan
      crossed = descriptor {outputEndpoint = 0x01}
      archives = R.StageArchives normal frozen
  unsupported <- R.issueStageLease candidate crossed
    (R.LeaseControl claim (\_ _ _ -> fail "unsupported endpoints sent a transfer") end)
  let refused = R.StageOwner (const (pure (Right unsupported)))
  R.runReadStage refused plan clock archives >>= check "guarded capture refuses crossed bulk endpoints"
    . (== R.RefusedLease R.UnsupportedStockEndpoints (R.LeaseEnded R.SoftwareDrained))
  check "refused guarded lease leaves no archive" . not =<< ((||) <$> doesPathExist normal <*> doesPathExist frozen)
  lease <- fixtureLease stockPath (guardRamPath fixture) candidate claim end
  result <- R.runReadStage (R.StageOwner (\_ -> pure (Right lease))) plan clock (R.StageArchives normal frozen)
  check "a full guarded freeze is still a diagnostic capture" (case result of
    R.StageFinished _ (R.FreezeVerdict (R.ArchiveCaptured 71 _)) (R.LeaseEnded R.SoftwareDrained) -> True
    _ -> False)
  image <- readGuardedRtb4Image staged boot sys
  let report state count hasTelemetry = guardedFreezeReport image frozen >>= \case
        J.Object fields -> do
          check "the report identifies a diagnostic, not a normal archive"
            (K.lookup "scope" fields == Just (J.String "FreezeDiagnosticArchive"))
          check "freeze report preserves the journal ending" (K.lookup "journal_state" fields == Just (J.String state))
          check "freeze report counts only verified windows" (K.lookup "windows_captured" fields == Just (J.Number count))
          check "the full capture contains telemetry and a prefix does not" (case K.lookup "telemetry" fields of
            Just J.Object{} -> hasTelemetry
            Just J.Null -> not hasTelemetry
            _ -> False)
        _ -> fail "missing freeze diagnostic report"
      rejected :: IO a -> IO ()
      rejected action = do
        outcome <- try (void action) :: IO (Either IOException ())
        check "unexpected archive acceptance" (either (const True) (const False) outcome)
  report "complete" 71 True
  reviewedImage <- prepareReviewedGuardedImage staged boot sys
  rejected (acceptedGuardedArchive reviewedImage frozen)
  journal <- B.readFile journalPath
  let prefix marker = C.unlines (takeWhile (not . C.isInfixOf marker) (C.lines journal))
      partial = prefix "\"ram-read\",\"pass=0;index=3;"
      noClose = prefix "\"close-reply\""
  B.writeFile journalPath (noClose <> "(1,\"camera\",\"\",\"session-uncertain\",\"close stopped\")\n")
  report "uncertain" 71 True
  B.writeFile journalPath (partial <> "(1,\"camera\",\"")
  report "incomplete" 3 False
  B.writeFile journalPath (partial <> "(1,\"camera\",\"\",\"close-reply\",\"\")\n")
  rejected (guardedFreezeReport image frozen)
  B.writeFile journalPath partial
  let firstWindow = frozen </> "ram" </> (ramCaptureName 0 0x40aca400 ++ ".bin")
  source <- B.readFile firstWindow
  (firstByte, rest) <- maybe (fail "identity window missing") pure (B.uncons source)
  B.writeFile firstWindow (B.cons (firstByte `xor` 1) rest)
  rejected (guardedFreezeReport image frozen)

data RestorationCase = Ordered | ReusedEpoch | OtherPrecheck | OtherPostArchive | OtherGuardOutgoing deriving (Eq)

stageControls :: FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> String -> GuardedFixture -> FilePath -> IO ()
stageControls root stockPlan manifest receipt stockPath hash guardedFixture archivedPost = do
  reviewed <- packet "full-order"
  digest <- right (precheckDigest hash)
  prior <- acceptedStockPre stockPlan manifest receipt digest stockPath
  stockReference <- loadStockReference stockPlan manifest
  guardedPlan <- R.loadGuardedPlan (guardPlanPath guardedFixture)
  guardedImage <- prepareReviewedGuardedImage (guardStagedPath guardedFixture) (guardBootPath guardedFixture)
    (guardSystemPath guardedFixture)
  preflightControls root stockPlan manifest (S.GuardedFiles (guardPlanPath guardedFixture)
    (guardStagedPath guardedFixture) (guardBootPath guardedFixture) (guardSystemPath guardedFixture))
  let stockRoute = stockReferencePlan stockReference
      stock = R.stockPrePlan stockRoute
      wrongRole = R.stockPostPlan prior stockRoute
      guardProof = acceptedGuardedArchive guardedImage
      epoch = A.AttachmentEpoch
      ended attached = pure (Just (A.CutAndDetached attached (A.DisabledSlot attached)))
      drained = const (pure (R.LeaseEnded R.SoftwareDrained))
      with name resolve action = slot (root </> name) $ \fd -> withPacket reviewed fd resolve action
      denied owner = A.claimNextStage owner >>= check "terminal authority grants nothing" . failed A.StageUnavailable
      archive name stage = let path = root </> (name ++ "-" ++ stage) in R.StageArchives path (path ++ "-freeze")
      accept = fmap (Just . A.AcceptedPre) . acceptStockCapture stockReference
      timedRoute start name plan acquire verify = do
        clock <- fixtureClock start
        pure (Just (A.StageRoute plan clock (archive name (show (R.stagePlanIdentity plan))) acquire verify))
      route name plan = timedRoute (case R.stagePlanIdentity plan of
        R.StockPre -> 1000000000
        R.GuardedRtb4 _ -> 2000000000
        R.StockPost _ -> 3000000000) name plan
      admit attached claim end closure grant = do
        lease <- fixtureLease stockPath (guardRamPath guardedFixture) (A.grantedStage grant) claim end
        pure (Right (A.AdmittedStage attached lease closure))
      normal attached = admit attached completeNormally drained (ended attached)

  firstBaseline <- newIORef Nothing
  forM_ [("sequence", Ordered), ("reused-epoch", ReusedEpoch), ("other-precheck", OtherPrecheck),
         ("other-post", OtherPostArchive), ("other-outgoing", OtherGuardOutgoing)] $ \(name, scenario) -> do
    captured <- newIORef Nothing
    let preArchive path = do
          pre <- acceptStockCapture stockReference path
          writeIORef captured (Just pre)
          when (scenario == Ordered) (writeIORef firstBaseline (Just pre))
          pure (Just (A.AcceptedPre pre))
        getCaptured = readIORef captured >>= maybe (fail "guarded stage before current stock capture") pure
        next grant = case A.grantedStage grant of
          R.StockPre -> timedRoute (if scenario == OtherPrecheck then 1100000000 else 1000000000)
            name stock (normal (epoch 11)) preArchive
          R.GuardedRtb4 preDigest -> do
            pre <- getCaptured
            check "only the newly captured precheck can bind the guarded stage" (preDigest == acceptedPrecheckDigest pre && preDigest /= digest)
            let guarded = R.guardedStagePlan pre guardedPlan
            route name guarded (normal (epoch (if scenario == ReusedEpoch then 11 else 12))) $ \path -> do
              when (scenario == Ordered) (rejectWrongFrame guardProof path)
              verifiedPath <- if scenario == OtherGuardOutgoing then alterOutgoing path else pure path
              accepted <- guardProof verifiedPath
              pure (Just (A.AcceptedGuarded preDigest accepted))
          R.StockPost preDigest -> do
            pre <- getCaptured
            check "the same precheck binds restoration" (preDigest == acceptedPrecheckDigest pre)
            let post = R.stockPostPlan pre stockRoute
            route name post (normal (epoch 13)) $ \path -> do
              baseline <- if scenario == OtherPrecheck
                then readIORef firstBaseline >>= maybe (fail "earlier stock baseline unavailable") pure
                else pure pre
              checked <- acceptStockRestoration stockReference baseline
                (if scenario == OtherPostArchive then archivedPost else path)
              pure (Just (A.AcceptedRestoration checked))
    with name next $ \owner -> do
      first <- A.claimNextStage owner >>= right
      check "fresh packet starts at ordinary stock" (A.grantedStage first == R.StockPre)
      A.completeStage owner first >>= check "actual baseline capture admits the guarded stage" . (== Right A.NextStageReady)
      second <- A.claimNextStage owner >>= right
      case scenario of
        ReusedEpoch -> do
          A.completeStage owner second >>= check "the prior epoch cannot be used for a new stage" . failed A.WrongOrReusedAttachment
          let path = normalArchiveOf (archive name (show (A.grantedStage second)))
          check "reused epoch produced no capture" . not =<< doesPathExist path
        OtherGuardOutgoing ->
          A.completeStage owner second >>= check "guarded proof must bind the actual outgoing journal" . failed A.WrongAcceptedArchive
        _ -> do
          A.completeStage owner second >>= check "guarded capture admits restoration" . (== Right A.NextStageReady)
          third <- A.claimNextStage owner >>= right
          restored <- A.completeStage owner third
          check "only the current paired stock restoration completes the packet"
            (restored == (if scenario == Ordered then Right A.PacketComplete else Left A.WrongAcceptedArchive))
      denied owner

  let failVerification _ = fail "terminal result must not reach verification"
      diagnostic R.BeforeNormal = pure R.BeginFreeze
      diagnostic R.AfterNormal = fail "diagnostic followed a normal capture"
      archiveLost name reason = do
        check "the lease still ends at the normal seal" (reason == R.ReadComplete)
        let journalPath = normalArchiveOf (archive name (show R.StockPre)) </> "outgoing.v1"
        renameFile journalPath (journalPath ++ ".displaced")
        drained reason
      refused =
        [ ("no-closure", stock, admit (epoch 11) completeNormally drained (pure Nothing), failVerification, A.MissingAttachmentEnd)
        , ("diagnostic", stock, admit (epoch 11) diagnostic drained (ended (epoch 11)), failVerification, A.UnhealthyStage)
        , ("stale-pair", stock, normal (epoch 11), const (pure (Just (A.AcceptedPre prior))), A.WrongAcceptedArchive)
        , ("wrong-plan", wrongRole, const (fail "wrong stage plan cannot acquire"), failVerification, A.WrongStageGrant)
        ]
  forM_ refused $ \(name, plan, acquire, verify, failure) -> with name (const (route name plan acquire verify)) $ \owner -> do
    grant <- A.claimNextStage owner >>= right
    A.completeStage owner grant >>= check name . failed failure
    denied owner

  forM_ [("uncertain-drain", const (pure (R.LeaseEnded R.SoftwareDrainUncertain))),
         ("failed-drain", const (ioError (userError "fixture drain failed"))),
         ("archive-lost", archiveLost "archive-lost")] $ \(name, end) -> do
    let close grant = do
          check "the owner learns of a failed stage before physical closure" =<< A.stageStopRequested grant
          ended (epoch 11)
        acquire grant = admit (epoch 11) completeNormally end (close grant) grant
    with name (const (route name stock acquire failVerification)) $ \owner -> do
      grant <- A.claimNextStage owner >>= right
      A.completeStage owner grant >>= check name . failed A.UnhealthyStage
      denied owner

  slot (root </> "alien") $ \fd -> withPacket reviewed fd (\_ -> fail "alien grant cannot resolve a route") $ \another -> do
    alien <- A.claimNextStage another >>= right
    with "crossed-attempt" (\_ -> fail "alien grant cannot resolve a route") $ \owner -> do
      _ <- A.claimNextStage owner >>= right
      A.completeStage owner alien >>= check "a grant from another attempt cannot acquire" . failed A.WrongStageGrant
      denied owner

  forM_ [False, True] $ \duringAcquire -> do
    entered <- newEmptyMVar
    deliver <- newEmptyMVar
    aborts <- newIORef []
    closures <- newIORef (0 :: Int)
    acquisitions <- newIORef (0 :: Int)
    idleClaims <- newIORef (0 :: Int)
    submissions <- newIORef (0 :: Int)
    let name = if duringAcquire then "stop-acquire" else "stop-route"
        pause = putMVar entered () >> takeMVar deliver
        path = normalArchiveOf (archive name (show R.StockPre))
        acquire grant = do
          modifyIORef' acquisitions (+ 1)
          when duringAcquire pause
          check "the acquiring owner sees the logical stop" =<< A.stageStopRequested grant
          lease <- R.issueStageLease (A.grantedStage grant) descriptor $ R.LeaseControl
            (\_ -> modifyIORef' idleClaims (+ 1) >> pure R.BeginNormal)
            (\_ _ _ -> modifyIORef' submissions (+ 1) >> pure (0, []))
            (\end -> modifyIORef' aborts (end :) >> drained end)
          pure (Right (A.AdmittedStage (epoch 11) lease (modifyIORef' closures (+ 1) >> ended (epoch 11))))
        resolve _ = do
          unless duringAcquire pause
          route name stock acquire failVerification
    with name resolve $ \owner -> do
      grant <- A.claimNextStage owner >>= right
      completion <- newEmptyMVar
      _ <- forkFinally (A.completeStage owner grant) (putMVar completion)
      takeMVar entered
      stopped <- timeout 2000000 (A.stopPacket owner)
      putMVar deliver ()
      check "stop does not wait for acquisition or route resolution" (stopped == Just ())
      observed <- takeMVar completion >>= either throwIO pure
      check "late acquisition cannot advance" (failed A.StageUnavailable observed)
      check "stopped stage never captured" . not =<< doesPathExist path
      check "a late route never invokes acquisition" . (== (if duringAcquire then 1 else 0)) =<< readIORef acquisitions
      check "a late lease never claims idle" . (== 0) =<< readIORef idleClaims
      check "a late lease sends nothing" . (== 0) =<< readIORef submissions
      check "a returned late lease was aborted once" . (== (if duringAcquire then [R.ReadAborted] else [])) =<< readIORef aborts
      check "a returned late lease was closed once" . (== (if duringAcquire then 1 else 0)) =<< readIORef closures
      denied owner

  forM_ [("stop-transfer", True), ("failure-before-drain", False)] $ \(name, explicitStop) -> do
    submitted <- newEmptyMVar
    deliver <- newEmptyMVar
    cleaning <- newEmptyMVar
    finishDrain <- newEmptyMVar
    submissions <- newIORef ([] :: [P.Transfer])
    let acquire grant = do
          lease <- R.issueStageLease (A.grantedStage grant) descriptor $ R.LeaseControl
            completeNormally
            (\_ transfer _ -> do
              modifyIORef' submissions (transfer :)
              putMVar submitted ()
              when explicitStop (readMVar deliver)
              pure (case transfer of
                P.ControlWrite _ _ _ _ out | explicitStop -> (length out, [])
                _ -> (0, [])))
            (\end -> putMVar cleaning end >> readMVar finishDrain >> drained end)
          pure (Right (A.AdmittedStage (epoch 11) lease (ended (epoch 11))))
    with name (const (route name stock acquire failVerification)) $ \owner -> do
      grant <- A.claimNextStage owner >>= right
      completion <- newEmptyMVar
      _ <- forkFinally (A.completeStage owner grant) (putMVar completion)
      wait "first transfer" (takeMVar submitted)
      when explicitStop (wait "stop during transfer" (A.stopPacket owner))
      wait "cut notification" (A.awaitStageStop grant)
      putMVar deliver ()
      end <- wait "software drain" (takeMVar cleaning)
      putMVar finishDrain ()
      result <- wait "stage return" (takeMVar completion) >>= either throwIO pure
      check "lease is aborted before stage closure" (end == R.ReadAborted)
      check "neither stop nor failure permits another request" . (\case [P.ControlWrite _ _ _ _ (0xc0:_)] -> True; _ -> False)
        =<< readIORef submissions
      check "stopped or failed capture cannot advance" (failed (if explicitStop then A.StageUnavailable else A.UnhealthyStage) result)
      denied owner

  enteredIdle <- newEmptyMVar
  blocked <- newEmptyMVar
  releases <- newIORef []
  closures <- newIORef (0 :: Int)
  submits <- newIORef (0 :: Int)
  let interrupted grant = do
        lease <- R.issueStageLease (A.grantedStage grant) descriptor $ R.LeaseControl
          (\_ -> putMVar enteredIdle () >> takeMVar blocked)
          (\_ _ _ -> modifyIORef' submits (+ 1) >> pure (0, []))
          (\end -> modifyIORef' releases (end :) >> drained end)
        pure (Right (A.AdmittedStage (epoch 11) lease (modifyIORef' closures (+ 1) >> ended (epoch 11))))
  with "interrupted" (const (route "interrupted" stock interrupted failVerification)) $ \owner -> do
    grant <- A.claimNextStage owner >>= right
    completion <- newEmptyMVar
    executing <- forkFinally (A.completeStage owner grant) (putMVar completion)
    takeMVar enteredIdle
    throwTo executing ThreadKilled
    observed <- takeMVar completion
    check "interrupt propagates after closure" (either ((== Just ThreadKilled) . fromException) (const False) observed)
    check "interrupt aborts the lease once" . (== [R.ReadAborted]) =<< readIORef releases
    check "interrupt closes the attachment once" . (== 1) =<< readIORef closures
    check "interrupt at first idle sends nothing" . (== 0) =<< readIORef submits
    denied owner

  forM_ [("stop-observe", id, \owner _ -> A.stopPacket owner)
        ,("stop-validate", unsafeInterleaveIO, \owner _ -> A.stopPacket owner)
        ,("stop-grant-during-verify", id, \_ grant -> A.notifyStageStop grant)] $ \(name, defer, stop) -> do
    entered <- newEmptyMVar
    deliver <- newEmptyMVar
    let verify path = defer (putMVar entered () >> takeMVar deliver >> accept path)
    with name (const (route name stock (normal (epoch 11)) verify)) $ \owner -> do
      grant <- A.claimNextStage owner >>= right
      completion <- newEmptyMVar
      _ <- forkFinally (A.completeStage owner grant) (putMVar completion)
      takeMVar entered
      stopped <- timeout 2000000 (stop owner grant)
      putMVar deliver ()
      check "stop does not wait for evidence or its validation" (stopped == Just ())
      observed <- takeMVar completion >>= either throwIO pure
      check "a late valid archive cannot undo a stop" (failed A.StageUnavailable observed)
      denied owner
  where
    wait label action = timeout 2000000 action >>= maybe (fail ("timed out: " ++ label)) pure
    normalArchiveOf (R.StageArchives path _) = path
    editFirstDispatch change bytes = case C.lines bytes of
      first:rest -> case readMaybe (C.unpack first) :: Maybe (Int, String, String, String, String) of
        Just (version, component, tick, event, body) -> do
          (newTick, newBody) <- change tick body
          pure (C.unlines (C.pack (show (version, component, newTick, event, newBody)) : rest))
        Nothing -> fail "first outgoing event did not parse"
      [] -> fail "missing outgoing dispatch"
    rejectWrongFrame guardProof path = do
      let outgoing = path </> "outgoing.v1"
      original <- B.readFile outgoing
      wrong <- editFirstDispatch (\tick body -> pure (tick, body ++ "00")) original
      result <- (B.writeFile outgoing wrong >> try (void (guardProof path)))
        `finally` B.writeFile outgoing original
      check "guarded proof rejects a wrong outgoing frame"
        (either (const True) (const False) (result :: Either IOException ()))
    alterOutgoing path = do
      let changed = path ++ "-different-outgoing"
          shift tick body = case readMaybe tick :: Maybe Word64 of
            Just timestamp -> pure (show (timestamp + 1), body)
            Nothing -> fail "outgoing event lacks a timestamp"
      D.createDirectory changed 0o700
      D.createDirectory (changed </> "ram") 0o700
      copyFile (path </> "journal.v1") (changed </> "journal.v1")
      copyFile (path </> "config-000000.bin") (changed </> "config-000000.bin")
      alternate <- B.readFile (path </> "outgoing.v1") >>= editFirstDispatch shift
      B.writeFile (changed </> "outgoing.v1") alternate
      names <- listDirectory (path </> "ram")
      forM_ names $ \name -> copyFile (path </> "ram" </> name) (changed </> "ram" </> name)
      pure changed

cutControls :: FilePath -> IO ()
cutControls root = do
  exercise "cut-before-request" 1 $ \clock authority grant epoch window -> do
    observing <- newEmptyMVar
    blocked <- newEmptyMVar
    revoked <- newEmptyMVar
    release <- newEmptyMVar
    let owner = Cut.CutOwner (putMVar observing () >> readMVar blocked)
          (putMVar revoked () >> readMVar release)
    (Cut.withCutGuard (readIORef clock) window owner grant epoch $ \guard -> do
      await "observer has started" (takeMVar observing)
      writeIORef clock (Cut.BootTime 10)
      await "first-request expiry starts revocation" (takeMVar revoked)
      await "cut must not wait for observation or revocation" (Cut.awaitCut guard)
        >>= check "first request expired at the boundary" . (== Cut.FirstRequestExpired)
      Cut.awaitFirstRequest guard >>= check "no submission was observed" . (== Cut.CutBeforeSubmission)
      A.stopPacket authority) `finally` putMVar release ()
  exercise "cut-hard-deadline" 2 $ \clock _ grant epoch window -> do
    current <- newIORef (Cut.ControllerRead (A.AttachmentEpoch 1) Cut.Sealed)
    oldSample <- newEmptyMVar
    revoked <- newEmptyMVar
    let sample = do
          value <- readIORef current
          void (tryPutMVar oldSample ())
          pure value
        owner = Cut.CutOwner sample (putMVar revoked ())
    Cut.withCutGuard (readIORef clock) window owner grant epoch $ \guard -> do
      await "observer sampled the previous epoch seal" (takeMVar oldSample)
      writeIORef current (Cut.ControllerRead epoch Cut.Submitted)
      await "current epoch first request" (Cut.awaitFirstRequest guard)
        >>= check "previous seal is not the new stage's cut" . (== Cut.ReadSubmitted)
      writeIORef clock (Cut.BootTime 20)
      await "hard stop after first request" (Cut.awaitCut guard)
        >>= check "hard limit applies with an unfinished read" . (== Cut.PowerDeadlineExpired)
      await "hard stop revokes the controller" (takeMVar revoked)
  exercise "cut-sealed-then-stopped" 1 $ \clock authority grant epoch window -> do
    revoked <- newEmptyMVar
    let owner = Cut.CutOwner (pure (Cut.ControllerRead epoch Cut.Sealed)) (putMVar revoked ())
    Cut.withCutGuard (readIORef clock) window owner grant epoch $ \guard -> do
      await "healthy seal without waiting for the reader" (Cut.awaitCut guard)
        >>= check "seal requests a normal cut" . (== Cut.ExchangeSealed)
      Cut.awaitFirstRequest guard >>= check "seal implies an on-time submission" . (== Cut.ReadSubmitted)
      A.stopPacket authority
      await "packet stop still revokes a sealed lease" (takeMVar revoked)
  forM_ [("sealed-controller-fault", \epoch -> pure (Cut.ControllerRead epoch Cut.Faulted))
        ,("sealed-epoch-change", \_ -> pure (Cut.ControllerRead (A.AttachmentEpoch 2) Cut.Sealed))
        ,("sealed-observation-loss", \_ -> ioError (userError "lost sealed epoch"))] $ \(label, unhealthy) ->
    exercise label 1 $ \clock _ grant epoch window -> do
      current <- newIORef (pure (Cut.ControllerRead epoch Cut.Sealed))
      revoked <- newEmptyMVar
      release <- newEmptyMVar
      let owner = Cut.CutOwner (readIORef current >>= id) (putMVar revoked () >> takeMVar release)
      (Cut.withCutGuard (readIORef clock) window owner grant epoch $ \guard -> do
        await "the successful exchange requested a normal cut" (Cut.awaitCut guard)
          >>= check "first cut was the seal" . (== Cut.ExchangeSealed)
        writeIORef clock (Cut.BootTime 25)
        writeIORef current (unhealthy epoch)
        await "the controller stays monitored after the seal" (takeMVar revoked)
        A.stageStopRequested grant >>= check "failure fences the grant before revocation returns"
        Cut.awaitCut guard >>= check "a later fault does not replace the first cut" . (== Cut.ExchangeSealed))
        `finally` putMVar release ()
  where
    await label action = timeout 2000000 action >>= maybe (fail label) pure
    exercise label epoch action = do
      window <- maybe (fail "invalid test window") pure (Cut.cutWindow (Cut.BootTime 10) (Cut.BootTime 20))
      clock <- newIORef (Cut.BootTime 0)
      reviewed <- packet label
      slot (root </> label) $ \fd -> withPacket reviewed fd (const (pure Nothing)) $ \authority -> do
        grant <- A.claimNextStage authority >>= right
        action clock authority grant (A.AttachmentEpoch epoch) window

cutNoticeControls :: IO ()
cutNoticeControls = do
  window <- maybe (fail "invalid test window") pure (Cut.cutWindow (Cut.BootTime 10) (Cut.BootTime 20))
  clock <- newIORef (Cut.BootTime 10)
  delivery <- Cut.deliverCutNotice (readIORef clock) (writeIORef clock (Cut.BootTime 14))
    >>= maybe (fail "successful cut notice has no timestamp") pure
  let interval (earliest, latest) = Cut.timeBounds (Cut.BootTime earliest) (Cut.BootTime latest)
      eligible now cut detached = maybe False (Cut.witnessedClosureInOrder window delivery (Cut.BootTime now))
        (Cut.ClosureTiming <$> interval cut <*> interval detached)
  forM_
    [ ("cut during notice delivery", 25, (11,11), (17,18), False)
    , ("cut coincident with notice delivery", 25, (14,14), (17,18), False)
    , ("cut potentially before notice delivery", 25, (13,15), (17,18), False)
    , ("cut and detach intervals overlap", 25, (15,18), (17,19), False)
    , ("cut and detach intervals touch", 25, (15,18), (18,19), False)
    , ("cut interval reaches hard cut", 25, (16,20), (21,22), False)
    , ("detach interval has not elapsed", 21, (16,19), (20,22), False)
    , ("reversed cut interval", 25, (17,16), (18,19), False)
    , ("ordered intervals after notice and before cutoff", 22, (16,19), (20,22), True)
    ] $ \(label, now, cut, detached, expected) -> check label (eligible now cut detached == expected)
  clockLost <- Cut.deliverCutNotice (ioError (userError "notice clock unavailable")) (pure ())
  check "a notice without a clock cannot qualify closure" (maybe True (const False) clockLost)

preflightControls :: FilePath -> FilePath -> FilePath -> S.GuardedFiles -> IO ()
preflightControls root plan manifest guarded = do
  let stock = S.StockFiles plan manifest
      attemptPreflight stockFiles guardedFiles =
        void (S.preparePacketInputs (S.PacketFiles stockFiles guardedFiles root))
  wrongManifest <- try (attemptPreflight (S.StockFiles plan plan) guarded) :: IO (Either P.BrokerFailure ())
  check "preflight refuses a substituted stock manifest" (either (const True) (const False) wrongManifest)
  wrongPlan <- try (attemptPreflight stock (guarded { S.guardedPlanFile = plan })) :: IO (Either P.BrokerFailure ())
  check "preflight refuses the stock plan for the guarded leg" (either (const True) (const False) wrongPlan)
  wrongBoot <- try (attemptPreflight stock (guarded { S.guardedBootFile = S.guardedSystemFile guarded }))
    :: IO (Either IOException ())
  check "preflight refuses a boot file that does not match the reviewed image" (either (const True) (const False) wrongBoot)

main :: IO ()
main = do
  tmp <- lookupEnv "TEST_TMPDIR" >>= maybe getTemporaryDirectory pure
  bracket (mkdtemp (tmp </> "rtb4-packet-authority-")) removeDirectoryRecursive $ \root -> do
    spendControls root
    cutControls root
    cutNoticeControls
    getArgs >>= \case
      [] -> pure ()
      ["--stock-precheck", plan, manifest, receipt, digest, path, guardPlan, staged, boot, sys, ram, post] ->
        stageControls root plan manifest receipt path digest (GuardedFixture guardPlan staged boot sys ram) post
      ["--guarded-freeze", plan, manifest, receipt, digest, path, guardPlan, staged, boot, sys, ram] ->
        freezeControls root plan manifest receipt digest path (GuardedFixture guardPlan staged boot sys ram)
      ["--preflight", plan, manifest, guardPlan, staged, boot, sys] ->
        preflightControls root plan manifest (S.GuardedFiles guardPlan staged boot sys)
      _ -> fail "expected --stock-precheck, --guarded-freeze, or --preflight PLAN MANIFEST GUARDED_PLAN STAGED FFBOOT FFSYS"
  putStrLn "RTB4 packet authority checks passed"
