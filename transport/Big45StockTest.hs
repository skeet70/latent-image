{-# LANGUAGE OverloadedStrings #-}
module Main where

import Control.Concurrent (Chan, MVar, forkIO, killThread, myThreadId, newChan, newEmptyMVar, putMVar, readChan, readMVar, takeMVar, threadDelay, writeChan)
import Control.Exception (IOException, SomeException, bracket, try)
import Control.Monad (forM_, unless, when)
import Data.Aeson ((.:))
import qualified Data.Aeson as Aeson
import qualified Data.Aeson.Types as AesonTypes
import Data.IORef (atomicModifyIORef', newIORef, readIORef, writeIORef)
import Data.List (stripPrefix)
import Data.Maybe (mapMaybe)
import Data.Time.Clock.POSIX (getPOSIXTime)
import FujiAF.Big45Stock
import FujiAF.TestScratch (scratchDirectory)
import System.Directory (canonicalizePath, createDirectoryIfMissing, createFileLink, doesDirectoryExist, doesFileExist, listDirectory, removePathForcibly, renameDirectory)
import System.Environment (getArgs, getEnv, getExecutablePath, lookupEnv, setEnv)
import System.Exit (ExitCode(ExitSuccess), exitFailure)
import System.FilePath ((</>), takeDirectory)
import System.Posix.Files (createNamedPipe, setFileMode)
import System.Process (readProcessWithExitCode)
import System.Timeout (timeout)
import Data.Word (Word64)

assert :: Bool -> String -> IO ()
assert valid message = unless valid (fail message)

data Fixture = Fixture
  { route :: StockPaths
  , eventFile :: FilePath
  , preResult :: FilePath
  , imageRead :: FilePath
  , usbRemoved :: MVar ()
  }

writeInput :: FilePath -> String -> IO ()
writeInput path text = createDirectoryIfMissing True (takeDirectory path) >> writeFile path text

mkFixture :: IO Fixture
mkFixture = do
  root <- scratchDirectory "big45-stock-"
  self <- getExecutablePath
  removed <- newEmptyMVar
  let scratch = root </> "private-data/scratch"
      bundle = scratch </> "KD1Compose/inputs/kd1-acfd51da"
      settings = scratch </> "APP1Stage/inputs/app1b-stock-reads"
      big1 = scratch </> "KD1Close/big1"
      big2 = scratch </> "KD1Close/big2"
      big3 = scratch </> "KD1Close/big3"
      camera = scratch </> "Big45Reader/inputs/camera-bound"
      offline = root </> "offline"
      events = root </> "events"
      before = root </> "before"
      image = root </> "image"
      result = root </> "result"
      usb = root </> "usb"
      fifo = root </> "stall"
      cameraScript = unlines
        [ "#!/bin/sh"
        , "[ \"$1\" = read-ram-admitted ] || exit 1"
        , "[ \"$2\" -gt 0 ] && [ \"$3\" -gt 0 ] && [ \"$4\" = 5 ] && [ \"$5\" = 12 ] || exit 1"
        , "name=${7##*/}"
        , "mkdir \"$7\""
        , "echo \"CAMERA $name\" >> \"$BIG45_TEST_EVENTS\""
        , "if [ \"$BIG45_TEST_READ_FAIL\" = \"$name\" ]; then exit 1; fi"
        , "if [ \"$BIG45_TEST_PENDING\" = \"$name\" ]; then read -r _ < \"$BIG45_TEST_FIFO\"; fi"
        , "if [ \"$BIG45_TEST_REPLACE_AFTER\" = \"$name\" ]; then"
        , "  rm -r \"$BIG45_TEST_PORT\"; mkdir \"$BIG45_TEST_PORT\""
        , "  printf '04cb\\n' > \"$BIG45_TEST_PORT/idVendor\""
        , "  printf 'ff80\\n' > \"$BIG45_TEST_PORT/idProduct\""
        , "  printf '5\\n' > \"$BIG45_TEST_PORT/busnum\""
        , "  printf '13\\n' > \"$BIG45_TEST_PORT/devnum\""
        , "fi"
        ]
      offlineScript = unlines
        [ "#!/bin/sh"
        , "echo \"CHECK $1\" >> \"$BIG45_TEST_EVENTS\""
        , "if [ \"$BIG45_TEST_PENDING\" = \"$1\" ]; then read -r _ < \"$BIG45_TEST_FIFO\"; fi"
        , "if [ \"$BIG45_TEST_CHECK_FAIL\" = restoration ]; then exit 1; fi"
        , "if [ \"$BIG45_TEST_CHECK_FAIL\" = wrong-restoration ]; then"
        , "  printf '{\"scope\":\"body-b-stock-restoration-byte-match\",\"precheck_receipt_sha256\":\"%064d\"}\\n' 0"
        , "  exit 0"
        , "fi"
        , "if [ \"$1\" = check-body-b-stock-restoration ]; then"
        , "  printf '{\"scope\":\"body-b-stock-restoration-byte-match\",\"precheck_receipt_sha256\":\"%s\"}\\n' \"$5\""
        , "else echo '{}'; fi"
        ]
      checker name = unlines
        [ "#!/bin/sh"
        , "echo \"CHECK " ++ name ++ "\" >> \"$BIG45_TEST_EVENTS\""
        , "if [ \"$BIG45_TEST_CHECK_FAIL\" = " ++ name ++ " ]; then exit 1; fi"
        , "if [ " ++ name ++ " = settings ] && [ \"$BIG45_TEST_EXPECT_NO_IMAGE\" = 1 ]; then"
        , "  [ \"$1\" = /dev/null ] && [ \"$3\" = \"$4\" ] || exit 1"
        , "fi"
        , "echo COLD"
        ]
  forM_
    [scratch </> "BodyBPump/inputs/task1-g1-plan.json", scratch </> "BodyBPump/inputs/task1-stock-manifest.tsv"
    ,bundle </> "preread-plan.json", bundle </> "log-map-plan.json", bundle </> "conditions.json"
    ,settings </> "settings-plan.json", settings </> "settings-windows"
    ,big1 </> "r0-stock-plan.json", big2 </> "tick-plan.json", big3 </> "settings-menu-q.txt"
    ] $ \path -> writeInput path "fixture\n"
  forM_ [settings </> "settings-plan.json", big1 </> "r0-stock-plan.json"] $ \path -> setFileMode path 0o600
  writeInput camera cameraScript
  writeInput offline offlineScript
  setFileMode camera 0o700
  setFileMode offline 0o700
  createFileLink self (bundle </> "session-conditions")
  writeInput (big1 </> "r0-check.sh") (checker "r0")
  writeInput (big2 </> "tick-check.sh") (checker "tick")
  writeInput (big3 </> "settings-check.sh") (checker "settings")
  writeFile events ""
  createDirectoryIfMissing True result
  createDirectoryIfMissing True usb
  createDirectoryIfMissing True (before </> "log-map")
  createDirectoryIfMissing True (before </> "settings")
  createDirectoryIfMissing True (before </> "archive")
  createDirectoryIfMissing True image
  writeFile (before </> "stock-pre-receipt.json") "{}\n"
  writeFile (before </> "archive-path.txt") (before </> "archive\n")
  setEnv "BIG45_TEST_EVENTS" events
  setEnv "BIG45_TEST_READ_FAIL" ""
  setEnv "BIG45_TEST_CHECK_FAIL" ""
  setEnv "BIG45_TEST_REPLACE_AFTER" ""
  setEnv "BIG45_TEST_EXPECT_NO_IMAGE" "0"
  setEnv "BIG45_TEST_PORT" (usb </> "5-2")
  setEnv "BIG45_TEST_PENDING" ""
  setEnv "BIG45_TEST_FIFO" fifo
  createNamedPipe fifo 0o600
  pure (Fixture ((productionPaths root offline result)
    { usbTree = usb, portWaitNanoseconds = 1000000000, inputPins = []
    , withUsbWatch = \watch -> watch (takeMVar removed)
    , readerBinding = CheckReaderBinding (pure ()), readerExecutable = ReaderExecutable camera
    }) events before image removed)

withFixture :: (Fixture -> IO ()) -> IO ()
withFixture action = bracket mkFixture (removePathForcibly . workspace . route) action

attach :: Fixture -> FilePath -> IO ()
attach fixture portName = do
  let pending = workspace (route fixture) </> "pending-usb"
      port = usbTree (route fixture) </> portName
  createDirectoryIfMissing True pending
  writeFile (pending </> "idVendor") "04cb\n"
  writeFile (pending </> "idProduct") "ff80\n"
  writeFile (pending </> "busnum") "5\n"
  writeFile (pending </> "devnum") "12\n"
  renameDirectory pending port

withAttach :: Fixture -> IO a -> IO a
withAttach fixture action = bracket (forkIO $ do
    threadDelay 120000
    attach fixture (usbPort (route fixture))
  ) killThread (const action)

detachPort :: StockPaths -> IO ()
detachPort paths = removePathForcibly (usbTree paths </> usbPort paths)

withOwner :: StockPaths -> Mode -> OperatorCommand -> (Notice -> IO ()) -> IO ()
withOwner paths mode afterPassed inspect = do
  commands <- newChan
  let notify notice = do
        inspect notice
        case notice of
          StockPassed -> writeChan commands afterPassed
          CutRequired _ -> do
            ports <- listDirectory (usbTree paths)
            mapM_ (removePathForcibly . (usbTree paths </>)) ports
            writeChan commands CutReported
          _ -> pure ()
  runStock paths mode (readChan commands) notify

stock :: StockPaths -> Mode -> IO ()
stock paths mode = withOwner paths mode Finish (const (pure ()))

bounded :: String -> IO a -> IO a
bounded label action = do
  outcome <- timeout 3000000 action
  maybe (fail ("Timed out: " ++ label)) pure outcome

nextNotice :: Chan Notice -> (Notice -> Bool) -> IO Notice
nextNotice notices predicate = bounded "waiting for sitting notice" loop
  where
    loop = do
      notice <- readChan notices
      if predicate notice then pure notice else loop

isCut :: Notice -> Bool
isCut (CutRequired _) = True
isCut _ = False

waitEvent :: Fixture -> String -> IO ()
waitEvent fixture expected = bounded expected loop
  where
    loop = do
      events <- lines <$> readFile (eventFile fixture)
      unless (expected `elem` events) (threadDelay 10000 >> loop)

onTime :: IO EpochSeconds
onTime = EpochSeconds . (subtract 1) . floor <$> getPOSIXTime

expectStop :: IO () -> IO ()
expectStop action = do
  outcome <- try action :: IO (Either SomeException ())
  case outcome of
    Left _ -> pure ()
    Right _ -> fail "BIG45 stock unexpectedly continued"

cameraReads :: Fixture -> IO [String]
cameraReads fixture = do
  entries <- lines <$> readFile (eventFile fixture)
  pure (mapMaybe (stripPrefix "CAMERA ") entries)

data Checker = Restoration | WrongRestoration | Conditions | LogMapShow | LogMapCompare | Settings | R0 | Tick
  deriving (Eq, Show)

data Failure = Healthy | G1ReadFails | CheckerFails Checker
  deriving (Eq, Show)

checkerName :: Checker -> String
checkerName Restoration = "restoration"
checkerName WrongRestoration = "wrong-restoration"
checkerName Conditions = "conditions"
checkerName LogMapShow = "log-map-show"
checkerName LogMapCompare = "log-map-compare"
checkerName Settings = "settings"
checkerName R0 = "r0"
checkerName Tick = "tick"

checkerEvent :: Checker -> String
checkerEvent Restoration = "check-body-b-stock-restoration"
checkerEvent WrongRestoration = "check-body-b-stock-restoration"
checkerEvent checker = checkerName checker

runCase :: Failure -> (Fixture -> EpochSeconds -> Mode) -> [String] -> IO ()
runCase failure mode expected = withFixture $ \fixture -> do
  setEnv "BIG45_TEST_READ_FAIL" (if failure == G1ReadFails then "g1" else "")
  setEnv "BIG45_TEST_CHECK_FAIL" (case failure of CheckerFails checker -> checkerName checker; _ -> "")
  on <- onTime
  let routeMode = mode fixture on
  setEnv "BIG45_TEST_EXPECT_NO_IMAGE" (case routeMode of Post _ _ Nothing -> "1"; _ -> "0")
  notices <- newIORef []
  let run = withOwner (route fixture) routeMode Finish $ \notice -> do
        when (notice == SittingClosed) (assertTerminal fixture "closed")
        atomicModifyIORef' notices (\seen -> (notice : seen, ()))
  withAttach fixture $ case failure of
    Healthy -> run
    _ -> expectStop run
  observed <- reverse <$> readIORef notices
  assert (any isCut observed && CutAcknowledged `elem` observed && GroupGone `elem` observed)
    "stock sitting did not request a cut and require reported power removal and group termination"
  case failure of
    Healthy -> do
      assert (StockPassed `elem` observed && SittingClosed `elem` observed) "healthy stock did not close"
      assertTerminal fixture "closed"
    G1ReadFails -> do
      assert (StockPassed `notElem` observed) "failed camera read reported passing checks"
      assertTerminal fixture "quarantine-retained-or-uncertain"
    _ -> assert (StockPassed `notElem` observed) "failed stock reported passing checks"
  actual <- cameraReads fixture
  assert (actual == expected) ("unexpected camera reads after " ++ show failure ++ ": " ++ show actual)
  events <- lines <$> readFile (eventFile fixture)
  case failure of
    CheckerFails checker -> assert (("CHECK " ++ checkerEvent checker) `elem` events) ("failed checker was not reached: " ++ show checker)
    Healthy -> case routeMode of
      Post _ _ _ -> assert ("CHECK settings" `elem` events) "post omitted the settings comparison"
      Pre _ -> pure ()
    _ -> pure ()

terminalFile :: Fixture -> FilePath
terminalFile fixture = resultDirectory (route fixture) </> "stock-terminal.json"

readClosure :: Fixture -> IO (Either String String)
readClosure fixture = do
  reportFile <- try (Aeson.eitherDecodeFileStrict' (terminalFile fixture))
  pure $ case reportFile of
    Left (failure :: IOException) -> Left (show failure)
    Right reportValue -> reportValue >>= AesonTypes.parseEither (Aeson.withObject "terminal report" (.: "closure"))

assertTerminal :: Fixture -> String -> IO ()
assertTerminal fixture expected = do
  closure <- readClosure fixture
  assert (closure == Right expected) ("unexpected terminal report: " ++ show closure)

replacementDuring :: String -> OperatorCommand -> [String] -> IO ()
replacementDuring readName afterPassed expected = withFixture $ \fixture -> do
  let paths = route fixture
      retained = "quarantine-retained-or-uncertain"
  setEnv "BIG45_TEST_REPLACE_AFTER" readName
  on <- onTime
  atNotice <- newIORef Nothing
  withAttach fixture $ bounded "stopping after USB generation replacement" $ expectStop $
    withOwner paths (Pre on) afterPassed $ \notice -> case notice of
      CutRequired _ -> putMVar (usbRemoved fixture) ()
      AttachBlocked -> readClosure fixture >>= writeIORef atNotice . Just
      SittingClosed -> writeIORef atNotice (Just (Right "closed"))
      _ -> pure ()
  readIORef atNotice >>= \seen -> assert (seen == Just (Right retained))
    ("replacement did not publish a retained report before the terminal notice: " ++ show seen)
  assertTerminal fixture retained
  observed <- cameraReads fixture
  assert (observed == expected) ("unexpected read on replacement attachment: " ++ show observed)

preMode :: Fixture -> EpochSeconds -> Mode
preMode _ = Pre

postMode :: Fixture -> EpochSeconds -> Mode
postMode fixture on = Post on (preResult fixture) (Just (imageRead fixture))

postNoneMode :: Fixture -> EpochSeconds -> Mode
postNoneMode fixture on = Post on (preResult fixture) Nothing

nativeChecker :: [String] -> IO ()
nativeChecker args = do
  let name = case args of
        ["check", _, _] -> "conditions"
        ["log-map", "show", _] -> "log-map-show"
        ["log-map", "compare", _, _] -> "log-map-compare"
        _ -> "bad-arguments"
  events <- getEnv "BIG45_TEST_EVENTS"
  appendFile events ("CHECK " ++ name ++ "\n")
  fault <- lookupEnv "BIG45_TEST_CHECK_FAIL"
  when (name == "bad-arguments" || fault == Just name) exitFailure
  putStrLn "COLD"

runTests :: FilePath -> IO ()
runTests sweeper = do
  let initial = ["g1", "preread", "log-map"]
      settings = initial ++ ["settings"]
      r0 = settings ++ ["r0"]
      allReads = r0 ++ ["tick"]
  runCase Healthy preMode allReads
  runCase G1ReadFails preMode ["g1"]
  replacementDuring "g1" Finish ["g1"]
  replacementDuring "freeze" Freeze (allReads ++ ["freeze"])
  withFixture $ \fixture -> do
    setEnv "BIG45_TEST_READ_FAIL" "freeze"
    on <- onTime
    withAttach fixture $ expectStop (withOwner (route fixture) (Pre on) Freeze (const (pure ())))
    assertTerminal fixture "quarantine-retained-or-uncertain"
    observed <- cameraReads fixture
    assert (observed == allReads ++ ["freeze"]) "failed freeze permitted another camera read"
  runCase (CheckerFails Conditions) preMode initial
  runCase (CheckerFails LogMapShow) preMode initial
  runCase (CheckerFails Restoration) postMode initial
  runCase (CheckerFails WrongRestoration) postMode initial
  runCase (CheckerFails Conditions) postMode initial
  runCase (CheckerFails LogMapCompare) postMode initial
  runCase (CheckerFails Settings) postMode settings
  runCase (CheckerFails Settings) postNoneMode settings
  runCase (CheckerFails R0) postMode r0
  runCase (CheckerFails Tick) postMode allReads
  runCase Healthy postMode allReads
  runCase Healthy postNoneMode allReads
  withFixture $ \fixture -> do
    on <- onTime
    attach fixture (usbPort (route fixture))
    expectStop (stock (route fixture) (Pre on))
    cameraReads fixture >>= \observed -> assert (null observed) "a preattached camera received a read"
  withFixture $ \fixture -> do
    on <- onTime
    expectStop (stock (route fixture) {portWaitNanoseconds = 50000000} (Pre on))
    cameraReads fixture >>= \observed -> assert (null observed) "a missing port received a read"
  withFixture $ \fixture -> do
    on <- onTime
    attach fixture "6-1"
    samples <- newIORef (0 :: Int)
    let clock = atomicModifyIORef' samples (\n -> (n + 1, if n == 0 then 0 else 2000000000 :: Word64))
    expectStop (stock (route fixture) {monotonicNanos = clock} (Pre on))
    cameraReads fixture >>= \observed -> assert (null observed) "a preattached camera on another port received a read"
    readIORef samples >>= \count -> assert (count == 0) "a preattached camera on another port reached READY"
  withFixture $ \fixture -> do
    on <- onTime
    samples <- newIORef (0 :: Int)
    let clock = do
          sample <- atomicModifyIORef' samples (\n -> (n + 1, n))
          case sample of
            0 -> pure (0 :: Word64)
            1 -> attach fixture (usbPort (route fixture)) >> pure 10
            _ -> pure 60
    expectStop (stock (route fixture) {monotonicNanos = clock, portWaitNanoseconds = 50} (Pre on))
    cameraReads fixture >>= \observed -> assert (null observed) "a port first observed after the deadline received a read"
  withFixture $ \fixture -> do
    on <- onTime
    let camera = workspace (route fixture) </> "private-data/scratch/Big45Reader/inputs/camera-bound"
    withAttach fixture $ expectStop (stock (route fixture) {inputPins = [Pin camera (ExpectedDigest (replicate 64 '0'))]} (Pre on))
    cameraReads fixture >>= \observed -> assert (null observed) "a failed input pin reached USB"
  withFixture $ \fixture -> do
    on <- onTime
    let receipt = preResult fixture </> "stock-pre-receipt.json"
    removePathForcibly receipt
    createDirectoryIfMissing True receipt
    withAttach fixture $ expectStop (stock (route fixture) (postMode fixture on))
    cameraReads fixture >>= \observed -> assert (null observed) "a directory receipt reached USB"
  withFixture $ \fixture -> do
    on <- onTime
    let archive = preResult fixture </> "archive-path.txt"
    writeFile archive (preResult fixture </> "missing\n")
    withAttach fixture $ expectStop (stock (route fixture) (postMode fixture on))
    cameraReads fixture >>= \observed -> assert (null observed) "a missing pre archive reached USB"
  forM_ ["settings", "log-map"] $ \name -> withFixture $ \fixture -> do
    on <- onTime
    let directory = preResult fixture </> name
    removePathForcibly directory
    writeFile directory "not a directory\n"
    withAttach fixture $ expectStop (stock (route fixture) (postMode fixture on))
    cameraReads fixture >>= \observed -> assert (null observed) ("a file in place of " ++ name ++ " reached USB")
  detachPending "g1" "CAMERA g1" ["g1"]
  detachPending "check-body-b-stock-pre" "CHECK check-body-b-stock-pre" initial
  withFixture $ \fixture -> do
    on <- onTime
    withAttach fixture $ expectStop (withOwner (route fixture) (Pre on) Freeze (const (pure ())))
    observed <- cameraReads fixture
    assert (observed == allReads ++ ["freeze"]) "freeze did not serialize exactly one read after the passed stock route"
  admissionDeadline
  lateCutReport (Nanoseconds 100) (Nanoseconds 100)
  lateCutReport (Nanoseconds 200) (Nanoseconds 101)
  reapDeadline
  ownerWindow 89 SittingClosed
  ownerWindow 90 AttachBlocked
  ownerWindow 91 AttachBlocked
  ownerWindowExpiresDuringClosure TerminalPublication
  ownerWindowExpiresDuringClosure QuarantineRelease
  monitorFailsDuringQuarantineRelease
  stopBeforePermit
  abortDuringReaderBinding
  preparationRefuses UnwritableReport
  preparationRefuses UnarmedMonitor
  brokenCutOutput False
  brokenCutOutput True
  monitorUncertainDuringCut
  usbProbeFailure
  usbProbeDeadline
  exclusiveTerminal
  publicationFailure
  agedQuarantines sweeper
  withFixture $ \fixture -> do
    on <- onTime
    let paths = route fixture
        held = productionPaths (workspace paths) (offlineChecker paths) (resultDirectory paths)
    expectStop (runStock held {withUsbWatch = \_ -> appendFile (eventFile fixture) "ARMED\n"}
      (Pre on) (fail "operator input requested") (const (pure ())))
    observed <- readFile (eventFile fixture)
    assert (null observed) "held reader armed the USB watch"
    doesFileExist (terminalFile fixture) >>= \exists -> assert (not exists) "held reader started a sitting"
  putStrLn "BIG45 stock sitting tests passed"

detachPending :: String -> String -> [String] -> IO ()
detachPending stalled event expected = withFixture $ \fixture -> do
  let paths = route fixture
  setEnv "BIG45_TEST_PENDING" stalled
  on <- onTime
  done <- newEmptyMVar
  notices <- newChan
  commands <- newChan
  let run = try (runStock paths (Pre on) (readChan commands) (writeChan notices)) >>= putMVar done
  withAttach fixture $ bracket (forkIO run) killThread $ \_ -> do
    waitEvent fixture event
    detachPort paths
    attach fixture (usbPort paths)
    putMVar (usbRemoved fixture) ()
    cut <- nextNotice notices isCut
    assert (cut == CutRequired "USB detached") "detached USB did not stop the sitting"
    _ <- nextNotice notices (== GroupGone)
    cameraReads fixture >>= \observed -> assert (observed == expected) "read continued after a pending detach"
    detachPort paths
    writeChan commands CutReported
    outcome <- bounded "closing detached sitting" (takeMVar done)
    case outcome of
      Left (_ :: SomeException) -> pure ()
      Right () -> fail "detach reported a successful sitting"

admissionDeadline :: IO ()
admissionDeadline = withFixture $ \fixture -> do
  let marker = workspace (route fixture) </> "quarantine"
  now <- newIORef (Nanoseconds 0)
  commands <- newChan
  notices <- newChan
  readingPort <- newEmptyMVar
  release <- newEmptyMVar
  done <- newEmptyMVar
  let sitting = Sitting marker (terminalFile fixture) Nothing (pure ()) (Limits (Nanoseconds 100) (Nanoseconds 10) (Nanoseconds 90))
        (readIORef now) (readChan commands) (writeChan notices)
        (\watch -> watch (takeMVar (usbRemoved fixture))) (pure UsbClear) (const (pure True))
      lateLog = resultDirectory (route fixture) </> "admitted.log"
      normal reader = do
        whileAdmitting reader (Nanoseconds 20) (putMVar readingPort () >> takeMVar release)
        runGroup reader "/bin/true" [] lateLog
      run = try (runSitting sitting normal (const (fail "unexpected freeze"))) >>= putMVar done
  bracket (forkIO run) killThread $ \_ -> do
    bounded "positive admission held" (takeMVar readingPort)
    writeIORef now (Nanoseconds 20)
    cut <- nextNotice notices isCut
    assert (cut == CutRequired "USB admission deadline reached") "admission cleanup delayed the cut"
    putMVar release ()
    writeChan commands CutReported
    outcome <- bounded "closing expired admission" (takeMVar done)
    case outcome of
      Left (_ :: SomeException) -> pure ()
      Right () -> fail "expired admission reported successful sitting"
    doesFileExist lateLog >>= \exists -> assert (not exists) "late admission ran the reader"

lateCutReport :: Nanoseconds -> Nanoseconds -> IO ()
lateCutReport hardDeadline reportedAt = withFixture $ \fixture -> do
  let marker = workspace (route fixture) </> "quarantine"
  now <- newIORef (Nanoseconds 0)
  commands <- newChan
  notices <- newChan
  done <- newEmptyMVar
  let sitting = Sitting marker (terminalFile fixture) Nothing (pure ()) (Limits hardDeadline (Nanoseconds 10) (Nanoseconds 90))
        (readIORef now) (readChan commands) (writeChan notices)
        (\watch -> watch (takeMVar (usbRemoved fixture))) (pure UsbClear) (const (pure True))
      normal reader = tightenCutDeadline reader (Nanoseconds 100)
      run = try (runSitting sitting normal (const (fail "unexpected freeze"))) >>= putMVar done
  bracket (forkIO run) killThread $ \_ -> do
    _ <- nextNotice notices (== StockPassed)
    writeIORef now (Nanoseconds 100)
    cut <- nextNotice notices isCut
    assert (cut == CutRequired "power deadline reached") "hard cut deadline did not request a cut"
    _ <- nextNotice notices (== GroupGone)
    writeIORef now reportedAt
    writeChan commands CutReported
    _ <- nextNotice notices (== CutAcknowledged)
    outcome <- bounded "closing after late cut report" (takeMVar done)
    case outcome of
      Left (_ :: SomeException) -> pure ()
      Right () -> fail "late cut report passed the sitting"
    notice <- nextNotice notices (const True)
    assert (notice == AttachBlocked) "late cut report gave attachment clearance"
    assertTerminal fixture "quarantine-retained-or-uncertain"

reapDeadline :: IO ()
reapDeadline = withFixture $ \fixture -> do
  let marker = workspace (route fixture) </> "quarantine"
  now <- newIORef (Nanoseconds 0)
  commands <- newChan
  notices <- newChan
  reaping <- newEmptyMVar
  release <- newEmptyMVar
  done <- newEmptyMVar
  let sitting = Sitting marker (terminalFile fixture) Nothing (pure ()) (Limits (Nanoseconds 200) (Nanoseconds 10) (Nanoseconds 90))
        (readIORef now) (readChan commands) (writeChan notices)
        (\watch -> watch (takeMVar (usbRemoved fixture))) (pure UsbClear)
        (\_ -> putMVar reaping () >> takeMVar release)
      readerPath = resultDirectory (route fixture) </> "pending"
      normal reader = runGroup reader "/bin/sh" ["-c", "echo PENDING >> \"$BIG45_TEST_EVENTS\"; read -r _ < \"$BIG45_TEST_FIFO\""] readerPath
      run = try (runSitting sitting normal (const (fail "unexpected freeze"))) >>= putMVar done
  bracket (forkIO run) killThread $ \_ -> do
    waitEvent fixture "PENDING"
    writeIORef now (Nanoseconds 100)
    writeChan commands Abort
    _ <- nextNotice notices isCut
    bounded "group proof pending" (takeMVar reaping)
    writeIORef now (Nanoseconds 110)
    _ <- nextNotice notices (== AttachBlocked)
    putMVar release True
    writeChan commands CutReported
    outcome <- bounded "closing quarantined sitting" (takeMVar done)
    case outcome of
      Left (_ :: SomeException) -> pure ()
      Right () -> fail "late reap proof cleared the sitting"
    assertTerminal fixture "quarantine-retained-or-uncertain"
    let another = sitting {terminalReport = resultDirectory (route fixture) </> "retry.json"}
    expectStop (runSitting another (const (fail "opened a second sitting")) (const (fail "unexpected freeze")))
    _ <- nextNotice notices (== AttachBlocked)
    pure ()

ownerWindow :: Word64 -> Notice -> IO ()
ownerWindow delay expected = withFixture $ \fixture -> do
  let marker = workspace (route fixture) </> "quarantine"
  now <- newIORef (Nanoseconds 0)
  commands <- newChan
  notices <- newChan
  done <- newEmptyMVar
  let sitting = Sitting marker (terminalFile fixture) Nothing (pure ()) (Limits (Nanoseconds 200) (Nanoseconds 10) (Nanoseconds 90))
        (readIORef now) (readChan commands) (writeChan notices)
        (\watch -> watch (takeMVar (usbRemoved fixture))) (pure UsbClear) (const (pure True))
      run = try (runSitting sitting (const (pure ())) (const (fail "unexpected freeze"))) >>= putMVar done
  bracket (forkIO run) killThread $ \_ -> do
    _ <- nextNotice notices (== StockPassed)
    writeChan commands Finish
    _ <- nextNotice notices isCut
    _ <- nextNotice notices (== GroupGone)
    writeIORef now (Nanoseconds delay)
    writeChan commands CutReported
    terminal <- nextNotice notices (\notice -> notice == AttachBlocked || notice == SittingClosed)
    assert (terminal == expected) "owner report window gave the wrong clearance"
    outcome <- bounded "closing owner-report sitting" (takeMVar done)
    case outcome of
      Left (_ :: SomeException) -> assert (expected == AttachBlocked) "timely report failed"
      Right () -> assert (expected == SittingClosed) "late report passed"
    assertTerminal fixture (if expected == SittingClosed then "closed" else "quarantine-retained-or-uncertain")

data ClosureBoundary = TerminalPublication | QuarantineRelease

ownerWindowExpiresDuringClosure :: ClosureBoundary -> IO ()
ownerWindowExpiresDuringClosure boundary = withFixture $ \fixture -> do
  let marker = workspace (route fixture) </> "quarantine"
  now <- newIORef (Nanoseconds 0)
  commands <- newChan
  notices <- newChan
  done <- newEmptyMVar
  let tick = do
        expired <- case boundary of
          TerminalPublication -> (== Right "closed") <$> readClosure fixture
          QuarantineRelease -> not <$> doesDirectoryExist marker
        when expired (writeIORef now (Nanoseconds 90))
        readIORef now
      sitting = Sitting marker (terminalFile fixture) Nothing (pure ()) (Limits (Nanoseconds 200) (Nanoseconds 10) (Nanoseconds 90))
        tick (readChan commands) (writeChan notices)
        (\watch -> watch (takeMVar (usbRemoved fixture))) (pure UsbClear) (const (pure True))
      run = expectStop (runSitting sitting (const (pure ())) (const (fail "unexpected freeze"))) >> putMVar done ()
  bracket (forkIO run) killThread $ \_ -> do
    _ <- nextNotice notices (== StockPassed)
    writeChan commands Finish
    _ <- nextNotice notices isCut
    _ <- nextNotice notices (== GroupGone)
    writeChan commands CutReported
    terminal <- nextNotice notices (\notice -> notice == AttachBlocked || notice == SittingClosed)
    assert (terminal == AttachBlocked) "a late closure released the sitting"
    bounded "stopping a late closure" (takeMVar done)
    assertTerminal fixture "quarantine-retained-or-uncertain"
    doesDirectoryExist marker >>= \present -> assert present "a late closure cleared quarantine"

monitorFailsDuringQuarantineRelease :: IO ()
monitorFailsDuringQuarantineRelease = withFixture $ \fixture -> do
  let marker = workspace (route fixture) </> "quarantine"
      another = resultDirectory (route fixture) </> "other.json"
  commands <- newChan
  notices <- newChan
  done <- newEmptyMVar
  releasing <- newEmptyMVar
  failMonitor <- newEmptyMVar
  faultSeen <- newEmptyMVar
  monitorThread <- newEmptyMVar
  let tick = do
        current <- myThreadId
        watcher <- readMVar monitorThread
        if current == watcher then putMVar faultSeen () else do
          present <- doesDirectoryExist marker
          unless present (putMVar releasing () >> takeMVar faultSeen)
        pure (Nanoseconds 0)
      watch use = do
        myThreadId >>= putMVar monitorThread
        use (takeMVar failMonitor >> fail "monitor lost events")
      sitting = Sitting marker (terminalFile fixture) Nothing (pure ()) (Limits (Nanoseconds 200) (Nanoseconds 10) (Nanoseconds 90))
        tick (readChan commands) (writeChan notices) watch (pure UsbClear) (const (pure True))
      noFreeze = const (fail "unexpected freeze")
      run = expectStop (runSitting sitting (const (pure ())) noFreeze) >> putMVar done ()
  bracket (forkIO run) killThread $ \_ -> do
    _ <- nextNotice notices (== StockPassed)
    writeChan commands Finish
    _ <- nextNotice notices isCut
    _ <- nextNotice notices (== GroupGone)
    writeChan commands CutReported
    bounded "waiting for quarantine release" (takeMVar releasing)
    retryNotices <- newChan
    let other = sitting {terminalReport = another, report = writeChan retryNotices}
        otherNormal _ = appendFile (eventFile fixture) "SECOND SITTING\n"
    bounded "refusing concurrent sitting at quarantine release" $ expectStop (runSitting other otherNormal noFreeze)
    _ <- nextNotice retryNotices (== AttachBlocked)
    readFile (eventFile fixture) >>= \events -> assert (null events) "another reader started during quarantine release"
    putMVar failMonitor ()
    terminal <- nextNotice notices (\notice -> notice == AttachBlocked || notice == SittingClosed)
    assert (terminal == AttachBlocked) "a failed USB monitor gave attachment clearance"
    bounded "closing with failed USB monitor" (takeMVar done)
    assertTerminal fixture "quarantine-retained-or-uncertain"
    doesDirectoryExist marker >>= \present -> assert present "a failed USB monitor cleared quarantine"

stopBeforePermit :: IO ()
stopBeforePermit = withFixture $ \fixture -> do
  let marker = workspace (route fixture) </> "quarantine"
  before <- newEmptyMVar
  release <- newEmptyMVar
  exited <- newEmptyMVar
  commands <- newChan
  let hook = putMVar before () >> takeMVar release
      notify notice = when (isCut notice) (putMVar release () >> writeChan commands CutReported)
      sitting = Sitting marker (terminalFile fixture) Nothing hook (Limits (Nanoseconds 200) (Nanoseconds 10) (Nanoseconds 90))
        (pure (Nanoseconds 0)) (readChan commands) notify
        (\watch -> watch (takeMVar (usbRemoved fixture))) (pure UsbClear) (const (pure True))
      normal reader =
        runGroup reader "/bin/sh" ["-c", "echo RAN >> \"$BIG45_TEST_EVENTS\""] (resultDirectory (route fixture) </> "pending")
      run = expectStop (runSitting sitting normal (const (fail "unexpected freeze"))) >> putMVar exited ()
  bracket (forkIO run) killThread $ \_ -> do
    bounded "launch held before writing permit" (takeMVar before)
    writeChan commands Abort
    bounded "stopping launch before permit" (takeMVar exited)
    observed <- readFile (eventFile fixture)
    assert (null observed) "a reader executed after disarm"

abortDuringReaderBinding :: IO ()
abortDuringReaderBinding = withFixture $ \fixture -> do
  on <- onTime
  started <- newEmptyMVar
  release <- newEmptyMVar
  done <- newEmptyMVar
  commands <- newChan
  notices <- newChan
  let paths = (route fixture) {readerBinding = CheckReaderBinding (putMVar started () >> takeMVar release)}
      run = expectStop (runStock paths (Pre on) (readChan commands) (writeChan notices)) >> putMVar done ()
  bracket (forkIO run) killThread $ \_ -> do
    bounded "reader binding started" (takeMVar started)
    writeChan commands Abort
    _ <- nextNotice notices isCut
    _ <- nextNotice notices (== GroupGone)
    writeChan commands CutReported
    bounded "closing while reader binding is pending" (takeMVar done)
    cameraReads fixture >>= \observed -> assert (null observed) "pending reader binding reached USB"

data PreparationFailure = UnwritableReport | UnarmedMonitor

preparationRefuses :: PreparationFailure -> IO ()
preparationRefuses failure = withFixture $ \fixture -> do
  let paths = route fixture
      marker = workspace paths </> "private-data/.big45-stock-5-2-quarantine"
  on <- onTime
  commands <- newChan
  notices <- newChan
  done <- newEmptyMVar
  opening <- newEmptyMVar
  let waitForRemoval = takeMVar (usbRemoved fixture)
      setup use = case failure of
        UnwritableReport -> createDirectoryIfMissing False (terminalFile fixture) >> use waitForRemoval
        UnarmedMonitor -> putMVar opening () >> waitForRemoval
      run = expectStop (runStock paths {withUsbWatch = setup} (Pre on) (readChan commands) (writeChan notices))
        >> putMVar done ()
  bracket (forkIO run) killThread $ \_ -> do
    case failure of
      UnwritableReport -> pure ()
      UnarmedMonitor -> bounded "opening detach monitor" (takeMVar opening) >> writeChan commands Abort
    _ <- nextNotice notices isCut
    _ <- nextNotice notices (== AttachBlocked)
    writeChan commands CutReported
    bounded "closing before initial report admission" (takeMVar done)
    cameraReads fixture >>= \observed -> assert (null observed) "incomplete preparation permitted a camera read"
    doesDirectoryExist marker >>= \exists -> assert exists "incomplete preparation released quarantine"

brokenCutOutput :: Bool -> IO ()
brokenCutOutput stall = withFixture $ \fixture -> do
  let marker = workspace (route fixture) </> "quarantine"
  now <- newIORef (Nanoseconds 0)
  commands <- newChan
  attempted <- newEmptyMVar
  done <- newEmptyMVar
  hold <- newEmptyMVar
  let notify notice = when (isCut notice) $ do
        putMVar attempted ()
        if stall then takeMVar hold else fail "stdout unavailable"
      sitting = Sitting marker (terminalFile fixture) Nothing (pure ()) (Limits (Nanoseconds 200) (Nanoseconds 10) (Nanoseconds 90))
        (readIORef now) (readChan commands) notify
        (\watch -> watch (takeMVar (usbRemoved fixture))) (pure UsbClear) (const (pure True))
      normal reader = runGroup reader "/bin/sh"
        ["-c", "sh -c 'echo $$ >> \"$BIG45_TEST_EVENTS\"; read -r _ < \"$BIG45_TEST_FIFO\"' & echo $$ >> \"$BIG45_TEST_EVENTS\"; wait"]
        (resultDirectory (route fixture) </> "pending")
      run = expectStop (runSitting sitting normal (const (fail "unexpected freeze"))) >> putMVar done ()
      pids = do
        observed <- lines <$> readFile (eventFile fixture)
        if length observed == 2 then pure observed else threadDelay 10000 >> pids
      notLive pid = do
        result <- try (readFile ("/proc" </> pid </> "stat") >>= \text -> pure $! words text !! 2)
        case result of
          Left (_ :: IOException) -> pure ()
          Right state -> unless (state == "Z" || state == "X") (threadDelay 10000 >> notLive pid)
  bracket (forkIO run) killThread $ \_ -> do
    members <- bounded "reader and descendant started" pids
    writeChan commands Abort
    bounded "broken cut notification attempted" (takeMVar attempted)
    bounded "reader and descendant disarmed despite notification failure" (mapM_ notLive members)
    writeIORef now (Nanoseconds (if stall then 90 else 10))
    bounded "closing after broken notification" (takeMVar done)
    assertTerminal fixture "quarantine-retained-or-uncertain"

monitorUncertainDuringCut :: IO ()
monitorUncertainDuringCut = withFixture $ \fixture -> do
  let paths = route fixture
  on <- onTime
  commands <- newChan
  notices <- newChan
  done <- newEmptyMVar
  let watch continuation = continuation (takeMVar (usbRemoved fixture) >> fail "monitor lost events")
      run = expectStop (runStock paths {withUsbWatch = watch} (Pre on) (readChan commands) (writeChan notices))
        >> putMVar done ()
  withAttach fixture $ bracket (forkIO run) killThread $ \_ -> do
    _ <- nextNotice notices (== StockPassed)
    writeChan commands Finish
    _ <- nextNotice notices isCut
    putMVar (usbRemoved fixture) ()
    _ <- nextNotice notices (== AttachBlocked)
    detachPort paths
    writeChan commands CutReported
    bounded "closing with failed monitor" (takeMVar done)
    assertTerminal fixture "quarantine-retained-or-uncertain"

usbProbeFailure :: IO ()
usbProbeFailure = withFixture $ \fixture -> do
  let paths = route fixture
      other = usbTree paths </> "6-1"
  on <- onTime
  commands <- newChan
  done <- newEmptyMVar
  let notify notice = case notice of
        StockPassed -> writeChan commands Finish
        CutRequired _ -> do
          detachPort paths
          createDirectoryIfMissing True (other </> "idVendor")
          writeChan commands CutReported
        _ -> pure ()
      run = expectStop (runStock paths (Pre on) (readChan commands) notify) >> putMVar done ()
  withAttach fixture $ bracket (forkIO run) killThread $ \_ -> do
    bounded "closing with ambiguous USB probe" (takeMVar done)
    assertTerminal fixture "quarantine-retained-or-uncertain"

usbProbeDeadline :: IO ()
usbProbeDeadline = withFixture $ \fixture -> do
  let marker = workspace (route fixture) </> "quarantine"
  now <- newIORef (Nanoseconds 0)
  commands <- newChan
  notices <- newChan
  started <- newEmptyMVar
  stalled <- newEmptyMVar
  done <- newEmptyMVar
  let sitting = Sitting marker (terminalFile fixture) Nothing (pure ())
        (Limits (Nanoseconds 200) (Nanoseconds 10) (Nanoseconds 90))
        (readIORef now) (readChan commands) (writeChan notices)
        (\watch -> watch (takeMVar (usbRemoved fixture)))
        (putMVar started () >> takeMVar stalled) (const (pure True))
      run = expectStop (runSitting sitting (const (pure ())) (const (fail "unexpected freeze"))) >> putMVar done ()
  bracket (forkIO run) killThread $ \_ -> do
    _ <- nextNotice notices (== StockPassed)
    writeChan commands Finish
    _ <- nextNotice notices isCut
    _ <- nextNotice notices (== GroupGone)
    writeChan commands CutReported
    bounded "waiting for the USB clearance probe" (takeMVar started)
    writeIORef now (Nanoseconds 90)
    terminal <- nextNotice notices (\notice -> notice == AttachBlocked || notice == SittingClosed)
    assert (terminal == AttachBlocked) "a pending USB clearance probe released the sitting"
    bounded "closing while USB clearance is pending" (takeMVar done)
    assertTerminal fixture "quarantine-retained-or-uncertain"
    let retry = sitting {terminalReport = resultDirectory (route fixture) </> "retry.json"}
    bounded "refusing a new sitting while quarantine is retained" $
      expectStop (runSitting retry (const (pure ())) (const (fail "unexpected freeze")))
    refused <- nextNotice notices (const True)
    assert (refused == AttachBlocked) "a second result path bypassed the quarantine"

exclusiveTerminal :: IO ()
exclusiveTerminal = withFixture $ \fixture -> do
  let root = workspace (route fixture)
  ready <- newEmptyMVar
  release <- newEmptyMVar
  done <- newEmptyMVar
  commands <- newChan
  let notify notice = case notice of
        StockPassed -> writeChan commands Finish
        CutRequired _ -> writeChan commands CutReported
        _ -> pure ()
      sitting = Sitting (root </> "quarantine") (terminalFile fixture) Nothing (pure ())
        (Limits (Nanoseconds 200) (Nanoseconds 10) (Nanoseconds 90))
        (pure (Nanoseconds 0)) (readChan commands) notify
        (\watch -> watch (takeMVar (usbRemoved fixture))) (pure UsbClear) (const (pure True))
      normal _ = putMVar ready () >> takeMVar release
      noFreeze _ = fail "unexpected freeze"
      otherRan _ = appendFile (eventFile fixture) "SECOND SITTING\n"
      run = try (runSitting sitting normal noFreeze) >>= putMVar done
  bracket (forkIO run) killThread $ \_ -> do
    bounded "waiting for first invocation" (takeMVar ready)
    assertTerminal fixture "quarantine-retained-or-uncertain"
    bounded "refusing concurrent invocation" $ expectStop $
      runSitting sitting {quarantine = root </> "other-quarantine"} otherRan noFreeze
    assertTerminal fixture "quarantine-retained-or-uncertain"
    putMVar release ()
    outcome <- bounded "closing first invocation" (takeMVar done)
    either (\(failure :: SomeException) -> fail (show failure)) pure outcome
    assertTerminal fixture "closed"
    events <- readFile (eventFile fixture)
    assert (null events) "second invocation replaced the first sitting"
    bounded "starting a separate sitting after successful closure" $
      runSitting sitting {terminalReport = resultDirectory (route fixture) </> "next.json"} (const (pure ())) noFreeze

publicationFailure :: IO ()
publicationFailure = withFixture $ \fixture -> do
  let paths = route fixture
      result = resultDirectory paths
      saved = workspace paths </> "saved-result"
      retry = workspace paths </> "retry"
  on <- onTime
  commands <- newChan
  closed <- newIORef False
  let notify notice = case notice of
        StockPassed -> writeChan commands Finish
        CutRequired _ -> do
          detachPort paths
          renameDirectory result saved
          writeChan commands CutReported
        SittingClosed -> writeIORef closed True
        _ -> pure ()
  withAttach fixture $ bounded "closing without report destination" $ expectStop $
    runStock paths (Pre on) (readChan commands) notify
  readIORef closed >>= \wasClosed -> assert (not wasClosed) "failed report publication announced closure"
  assertTerminal fixture {route = paths {resultDirectory = saved}} "quarantine-retained-or-uncertain"
  createDirectoryIfMissing True retry
  blocked <- newIORef False
  bounded "retry after failed report publication" $ expectStop $
    runStock paths {resultDirectory = retry} (Pre on) (fail "retry reached operator input")
      (\notice -> when (notice == AttachBlocked) (writeIORef blocked True))
  readIORef blocked >>= \wasBlocked -> assert wasBlocked "failed report publication permitted another sitting"

agedQuarantines :: FilePath -> IO ()
agedQuarantines sweeper = withFixture $ \fixture -> do
  let paths = route fixture
      root = workspace paths
      legacy = root </> "private-data/scratch/.big45-stock-5-2-quarantine"
      durable = root </> "private-data/.big45-stock-5-2-quarantine"
      expired = root </> "private-data/scratch/expired"
      git args = checked "git" ("-C" : root : args)
  createDirectoryIfMissing True legacy
  writeFile expired ""
  git ["init", "-q", "-b", "main"]
  writeInput (root </> "build-support/scratch-keep.txt") "# fixture\n"
  git ["add", "build-support/scratch-keep.txt"]
  git ["-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "commit", "-q", "-m", "fixture"]
  on <- onTime
  expectStop (stock paths (Pre on))
  now <- floor <$> getPOSIXTime :: IO Integer
  executable <- canonicalizePath sweeper
  checked executable ["--workspace", root, "--max-age-days", "7", "--apply", "--now", show (now + 8 * 86400)]
  doesFileExist expired >>= \exists -> assert (not exists) "aged scratch sweep did not apply"
  forM_ [legacy, durable] $ \marker ->
    doesDirectoryExist marker >>= \exists -> assert exists "aged scratch sweep removed a quarantine"
  let retry = root </> "retry"
  createDirectoryIfMissing True retry
  expectStop (stock paths {resultDirectory = retry} (Pre on))
  where
    checked command args = do
      (status, out, err) <- readProcessWithExitCode command args ""
      assert (status == ExitSuccess) (out ++ err)

main :: IO ()
main = do
  args <- getArgs
  case args of
    "check":_ -> nativeChecker args
    "log-map":_ -> nativeChecker args
    [sweeper] -> runTests sweeper
    _ -> fail "expected scratch expiry executable"
