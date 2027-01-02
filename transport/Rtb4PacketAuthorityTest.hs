{-# LANGUAGE LambdaCase #-}
module Main (main) where

import Control.Concurrent (forkFinally, newEmptyMVar, putMVar, readMVar, takeMVar)
import Control.Exception (bracket, throwIO)
import Control.Monad ((>=>), forM_, unless, void, when)
import Data.Either (lefts, rights)
import qualified Data.ByteString.Char8 as B
import FujiAF.BodyBStockArchive (AcceptedStockPre, acceptedPrecheckArchive, acceptedPrecheckDigest, acceptedStockPre, precheckDigest)
import FujiAF.ReadRam (readArchiveIdentity)
import qualified FujiAF.Rtb4PacketAuthority as A
import qualified FujiAF.Rtb4ReadStage as R
import System.Directory (doesPathExist, getTemporaryDirectory, removeDirectoryRecursive, renameFile)
import System.Environment (getArgs, lookupEnv)
import System.FilePath ((</>))
import System.IO.Unsafe (unsafeInterleaveIO)
import qualified System.Posix.Directory as D
import System.Posix.IO (OpenFileFlags(..), OpenMode(..), closeFd, defaultFileFlags, dupTo, openFd)
import System.Posix.Temp (mkdtemp)
import System.Posix.Types (Fd)
import System.Timeout (timeout)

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

withPacket :: A.ReviewedPacket -> Fd -> (A.StageGrant -> IO (Maybe A.StageEvidence))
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

  let intended = root </> "original-slot"
      replacement = root </> "reused-descriptor"
  slot intended $ \fd -> slot replacement $ \other -> do
    right =<< A.withOriginalProvision reviewed fd inert neverObserve (\provision -> do
      void (dupTo other fd)
      void (A.startPacket provision >>= right))
    check "spend stays on the original directory object" =<< doesPathExist (intended </> "spent")
    check "reused descriptor cannot redirect the spend" . not =<< doesPathExist (replacement </> "spent")

healthy :: AcceptedStockPre -> A.StageGrant -> A.AttachmentEpoch -> A.StageEvidence
healthy pre grant epoch = A.StageEvidence grant epoch result archive
  (Just (A.CutAndDetached epoch (A.DisabledSlot epoch)))
  where
    stage = A.grantedStage grant
    fixtureIdentity = readArchiveIdentity (B.pack (show stage)) B.empty
    (count, identity, archive) = case stage of
      R.StockPre -> (20, acceptedPrecheckArchive pre, A.AcceptedPre pre)
      R.GuardedRtb4 digest -> (71, fixtureIdentity, A.AcceptedGuarded digest fixtureIdentity)
      R.StockPost digest -> (20, fixtureIdentity, A.AcceptedRestoration digest fixtureIdentity)
    result = R.StageFinished stage (R.NormalVerdict (R.ArchiveCaptured count identity)) (R.LeaseEnded R.SoftwareDrained)

stageControls :: FilePath -> AcceptedStockPre -> IO ()
stageControls root pre = do
  reviewed <- packet "full-order"
  let epoch n = A.AttachmentEpoch n
      digest = acceptedPrecheckDigest pre
      observe grant = pure . Just $ healthy pre grant $ case A.grantedStage grant of
        R.StockPre -> epoch 11
        R.GuardedRtb4 _ -> epoch 12
        R.StockPost _ -> epoch 13
      with name observation action = slot (root </> name) $ \fd -> withPacket reviewed fd observation action
      denied owner = A.claimNextStage owner >>= check "terminal authority grants nothing" . failed A.StageUnavailable
  with "order" observe $ \owner -> do
    forM_ [(R.StockPre, A.NextStageReady), (R.GuardedRtb4 digest, A.NextStageReady), (R.StockPost digest, A.PacketComplete)] $ \(stage, expected) -> do
      grant <- A.claimNextStage owner >>= right
      check "the stage and this attempt's precheck are bound" (A.grantedStage grant == stage)
      observed <- A.completeStage owner grant >>= right
      check "valid archive and separate safe attachment end advance exactly once" (observed == expected)
    denied owner

  let withoutEnd grant = case healthy pre grant (epoch 11) of
        A.StageEvidence g e r proof _ -> pure (Just (A.StageEvidence g e r proof Nothing))
      uncertainDrain grant = case healthy pre grant (epoch 11) of
        A.StageEvidence g e _ proof closure -> pure (Just (A.StageEvidence g e
          (R.StageFinished R.StockPre (R.NormalVerdict (R.ArchiveCaptured 20 (acceptedPrecheckArchive pre)))
            (R.LeaseEnded R.SoftwareDrainUncertain)) proof closure))
      freeze grant = case healthy pre grant (epoch 11) of
        A.StageEvidence g e _ proof closure -> pure (Just (A.StageEvidence g e
          (R.StageFinished R.StockPre (R.FreezeVerdict (R.ArchiveCaptured 20 (acceptedPrecheckArchive pre)))
            (R.LeaseEnded R.SoftwareDrained)) proof closure))
      differentArchive grant = case healthy pre grant (epoch 11) of
        A.StageEvidence g e _ proof closure -> pure (Just (A.StageEvidence g e
          (R.StageFinished R.StockPre (R.NormalVerdict (R.ArchiveCaptured 20 (readArchiveIdentity B.empty B.empty)))
            (R.LeaseEnded R.SoftwareDrained)) proof closure))
  forM_ [("no-closure", withoutEnd, A.MissingAttachmentEnd), ("uncertain-drain", uncertainDrain, A.UnhealthyStage),
         ("diagnostic", freeze, A.UnhealthyStage), ("wrong-archive", differentArchive, A.WrongAcceptedArchive)] $ \(label, observation, wanted) -> with label observation $ \owner -> do
    grant <- A.claimNextStage owner >>= right
    A.completeStage owner grant >>= check label . failed wanted
    denied owner

  alien <- packet "wrong-attempt"
  slot (root </> "alien") $ \fd -> withPacket alien fd observe $ \different -> do
    original <- A.claimNextStage different >>= right
    with "crossed-attempt" (\_ -> observe original) $ \owner -> do
      grant <- A.claimNextStage owner >>= right
      A.completeStage owner grant >>= check "valid closure from another attempt cannot advance" . failed A.WrongStageGrant
      denied owner

  with "reused-epoch" (\grant -> pure (Just (healthy pre grant (epoch 11)))) $ \owner -> do
    first <- A.claimNextStage owner >>= right
    _ <- A.completeStage owner first >>= right
    second <- A.claimNextStage owner >>= right
    A.completeStage owner second >>= check "an attachment epoch cannot reappear in a later stage" . failed A.WrongOrReusedAttachment
    denied owner

  forM_ [("revocation-during-observation", id), ("revocation-during-validation", unsafeInterleaveIO)] $ \(label, defer) -> do
    entered <- newEmptyMVar
    deliver <- newEmptyMVar
    let receive grant = Just <$> defer (putMVar entered () >> takeMVar deliver >> pure (healthy pre grant (epoch 11)))
    with label receive $ \owner -> do
      grant <- A.claimNextStage owner >>= right
      completion <- newEmptyMVar
      _ <- forkFinally (A.completeStage owner grant) (putMVar completion)
      takeMVar entered
      stopped <- timeout 2000000 (A.stopPacket owner)
      putMVar deliver ()
      check "stop does not wait for evidence or its validation" (stopped == Just ())
      observed <- takeMVar completion >>= either throwIO pure
      check "a late valid receipt cannot undo a stop" (failed A.StageUnavailable observed)
      denied owner

main :: IO ()
main = do
  tmp <- lookupEnv "TEST_TMPDIR" >>= maybe getTemporaryDirectory pure
  bracket (mkdtemp (tmp </> "rtb4-packet-authority-")) removeDirectoryRecursive $ \root -> do
    spendControls root
    getArgs >>= \case
      [] -> pure ()
      ["--stock-precheck", plan, manifest, receipt, digest, path] -> do
        checkedDigest <- right (precheckDigest digest)
        pre <- acceptedStockPre plan manifest receipt checkedDigest path
        stageControls root pre
      _ -> fail "expected --stock-precheck PLAN MANIFEST RECEIPT SHA256 ARCHIVE"
  putStrLn "RTB4 packet authority checks passed"
