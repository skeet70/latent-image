module Main where

import Control.Concurrent (forkIO, killThread, threadDelay)
import Control.Exception (SomeException, bracket, try)
import Control.Monad (forM_, unless, when)
import Data.IORef (atomicModifyIORef', newIORef, readIORef)
import Data.List (isPrefixOf)
import Data.Time.Clock.POSIX (getPOSIXTime)
import FujiAF.Big45Stock
import FujiAF.TestScratch (scratchDirectory)
import System.Directory (createDirectoryIfMissing, createFileLink, removePathForcibly, renameDirectory)
import System.Environment (getArgs, getEnv, getExecutablePath, lookupEnv, setEnv)
import System.Exit (exitFailure)
import System.FilePath ((</>), takeDirectory)
import System.Posix.Files (setFileMode)
import Data.Word (Word64)

assert :: Bool -> String -> IO ()
assert valid message = unless valid (fail message)

data Fixture = Fixture
  { route :: StockPaths
  , eventFile :: FilePath
  , preResult :: FilePath
  , imageRead :: FilePath
  }

writeInput :: FilePath -> String -> IO ()
writeInput path text = createDirectoryIfMissing True (takeDirectory path) >> writeFile path text

mkFixture :: IO Fixture
mkFixture = do
  root <- scratchDirectory "big45-stock-"
  self <- getExecutablePath
  let scratch = root </> "private-data/scratch"
      bundle = scratch </> "KD1Compose/inputs/kd1-acfd51da"
      settings = scratch </> "APP1Stage/inputs/app1b-stock-reads"
      big1 = scratch </> "KD1Close/big1"
      big2 = scratch </> "KD1Close/big2"
      big3 = scratch </> "KD1Close/big3"
      camera = big3 </> "read-tool/camera-61caa149"
      offline = root </> "offline"
      events = root </> "events"
      before = root </> "before"
      image = root </> "image"
      result = root </> "result"
      usb = root </> "usb"
      cameraScript = unlines
        [ "#!/bin/sh"
        , "echo \"CAMERA $(basename \"$3\")\" >> \"$BIG45_TEST_EVENTS\""
        , "mkdir \"$3\""
        , "if [ \"$BIG45_TEST_READ_FAIL\" = \"$(basename \"$3\")\" ]; then exit 1; fi"
        , "if [ \"$BIG45_TEST_REPLACE_AFTER\" = \"$(basename \"$3\")\" ]; then"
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
  pure (Fixture ((productionPaths root offline result)
    { usbTree = usb, portWaitNanoseconds = 1000000000, inputPins = [] }) events before image)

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
  pure [drop (length "CAMERA ") entry | entry <- entries, "CAMERA " `isPrefixOf` entry]

data Checker = Restoration | WrongRestoration | Conditions | LogMapShow | LogMapCompare | Settings | R0 | Tick
  deriving (Eq, Show)

data Failure = Healthy | G1ReadFails | ReplacedAfterG1 | CheckerFails Checker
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
  setEnv "BIG45_TEST_REPLACE_AFTER" (if failure == ReplacedAfterG1 then "g1" else "")
  setEnv "BIG45_TEST_CHECK_FAIL" (case failure of CheckerFails checker -> checkerName checker; _ -> "")
  on <- onTime
  let routeMode = mode fixture on
  setEnv "BIG45_TEST_EXPECT_NO_IMAGE" (case routeMode of Post _ _ Nothing -> "1"; _ -> "0")
  withAttach fixture $ case failure of
    Healthy -> runStock (route fixture) routeMode
    _ -> expectStop (runStock (route fixture) routeMode)
  actual <- cameraReads fixture
  assert (actual == expected) ("unexpected camera reads after " ++ show failure ++ ": " ++ show actual)
  events <- lines <$> readFile (eventFile fixture)
  case failure of
    CheckerFails checker -> assert (("CHECK " ++ checkerEvent checker) `elem` events) ("failed checker was not reached: " ++ show checker)
    Healthy -> case routeMode of
      Post _ _ _ -> assert ("CHECK settings" `elem` events) "post omitted the settings comparison"
      Pre _ -> pure ()
    _ -> pure ()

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

runTests :: IO ()
runTests = do
  let initial = ["g1", "preread", "log-map"]
      settings = initial ++ ["settings"]
      r0 = settings ++ ["r0"]
      allReads = r0 ++ ["tick"]
  runCase Healthy preMode allReads
  runCase G1ReadFails preMode ["g1"]
  runCase ReplacedAfterG1 preMode ["g1"]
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
    expectStop (runStock (route fixture) (Pre on))
    cameraReads fixture >>= \observed -> assert (null observed) "a preattached camera received a read"
  withFixture $ \fixture -> do
    on <- onTime
    expectStop (runStock (route fixture) {portWaitNanoseconds = 50000000} (Pre on))
    cameraReads fixture >>= \observed -> assert (null observed) "a missing port received a read"
  withFixture $ \fixture -> do
    on <- onTime
    attach fixture "6-1"
    samples <- newIORef (0 :: Int)
    let clock = atomicModifyIORef' samples (\n -> (n + 1, if n == 0 then 0 else 2000000000 :: Word64))
    expectStop (runStock (route fixture) {monotonicNanos = clock} (Pre on))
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
    expectStop (runStock (route fixture) {monotonicNanos = clock, portWaitNanoseconds = 50} (Pre on))
    cameraReads fixture >>= \observed -> assert (null observed) "a port first observed after the deadline received a read"
  withFixture $ \fixture -> do
    on <- onTime
    let camera = workspace (route fixture) </> "private-data/scratch/KD1Close/big3/read-tool/camera-61caa149"
    withAttach fixture $ expectStop (runStock (route fixture) {inputPins = [Pin camera (ExpectedDigest (replicate 64 '0'))]} (Pre on))
    cameraReads fixture >>= \observed -> assert (null observed) "a failed input pin reached USB"
  withFixture $ \fixture -> do
    on <- onTime
    let receipt = preResult fixture </> "stock-pre-receipt.json"
    removePathForcibly receipt
    createDirectoryIfMissing True receipt
    withAttach fixture $ expectStop (runStock (route fixture) (postMode fixture on))
    cameraReads fixture >>= \observed -> assert (null observed) "a directory receipt reached USB"
  withFixture $ \fixture -> do
    on <- onTime
    let archive = preResult fixture </> "archive-path.txt"
    writeFile archive (preResult fixture </> "missing\n")
    withAttach fixture $ expectStop (runStock (route fixture) (postMode fixture on))
    cameraReads fixture >>= \observed -> assert (null observed) "a missing pre archive reached USB"
  forM_ ["settings", "log-map"] $ \name -> withFixture $ \fixture -> do
    on <- onTime
    let directory = preResult fixture </> name
    removePathForcibly directory
    writeFile directory "not a directory\n"
    withAttach fixture $ expectStop (runStock (route fixture) (postMode fixture on))
    cameraReads fixture >>= \observed -> assert (null observed) ("a file in place of " ++ name ++ " reached USB")
  putStrLn "BIG45 stock fail-fast tests passed"

main :: IO ()
main = do
  args <- getArgs
  case args of
    "check":_ -> nativeChecker args
    "log-map":_ -> nativeChecker args
    _ -> runTests
