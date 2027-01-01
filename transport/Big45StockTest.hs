module Main where

import Control.Concurrent (forkIO, killThread, threadDelay)
import Control.Exception (SomeException, bracket, try)
import Control.Monad (forM_, unless)
import Data.List (isPrefixOf)
import Data.Time.Clock.POSIX (getPOSIXTime)
import FujiAF.Big45Stock
import FujiAF.TestScratch (scratchDirectory)
import System.Directory (createDirectoryIfMissing, removePathForcibly)
import System.Environment (setEnv)
import System.FilePath ((</>), takeDirectory)
import System.Posix.Files (setFileMode)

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
        , "if [ \"$BIG45_TEST_FAIL\" = \"$(basename \"$3\")\" ]; then exit 1; fi"
        ]
      offlineScript = unlines
        [ "#!/bin/sh"
        , "echo \"CHECK $1\" >> \"$BIG45_TEST_EVENTS\""
        , "if [ \"$BIG45_TEST_FAIL\" = restoration ]; then exit 1; fi"
        , "if [ \"$1\" = check-body-b-stock-restoration ]; then"
        , "  printf '{\"scope\":\"body-b-stock-restoration-byte-match\",\"precheck_receipt_sha256\":\"%s\"}\\n' \"$5\""
        , "else echo '{}'; fi"
        ]
      checker name = unlines
        [ "#!/bin/sh"
        , "echo \"CHECK " ++ name ++ "\" >> \"$BIG45_TEST_EVENTS\""
        , "if [ \"$BIG45_TEST_FAIL\" = " ++ name ++ " ]; then exit 1; fi"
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
  writeInput (bundle </> "session-conditions") (checker "conditions")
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
  setEnv "BIG45_TEST_FAIL" ""
  pure (Fixture ((productionPaths root offline result)
    { usbTree = usb, portWaitNanoseconds = 1000000000, inputPins = [] }) events before image)

withFixture :: (Fixture -> IO ()) -> IO ()
withFixture action = bracket mkFixture (removePathForcibly . workspace . route) action

withAttach :: Fixture -> IO a -> IO a
withAttach fixture action = bracket (forkIO $ do
    threadDelay 120000
    let port = usbTree (route fixture) </> usbPort (route fixture)
    createDirectoryIfMissing True port
    writeFile (port </> "idVendor") "04cb\n"
    writeFile (port </> "idProduct") "ff80\n"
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

runCase :: String -> (Fixture -> EpochSeconds -> Mode) -> [String] -> IO ()
runCase failure mode expected = withFixture $ \fixture -> do
  setEnv "BIG45_TEST_FAIL" failure
  on <- onTime
  withAttach fixture $ if null failure
    then runStock (route fixture) (mode fixture on)
    else expectStop (runStock (route fixture) (mode fixture on))
  actual <- cameraReads fixture
  assert (actual == expected) ("unexpected camera reads after " ++ failure ++ ": " ++ show actual)

preMode :: Fixture -> EpochSeconds -> Mode
preMode _ = Pre

postMode :: Fixture -> EpochSeconds -> Mode
postMode fixture on = Post on (preResult fixture) (Just (imageRead fixture))

main :: IO ()
main = do
  let initial = ["g1", "preread", "log-map"]
      settings = initial ++ ["settings"]
      r0 = settings ++ ["r0"]
      allReads = r0 ++ ["tick"]
  runCase "" preMode allReads
  runCase "g1" preMode ["g1"]
  runCase "conditions" preMode initial
  runCase "restoration" postMode initial
  runCase "settings" postMode settings
  runCase "r0" postMode r0
  runCase "tick" postMode allReads
  runCase "" postMode allReads
  withFixture $ \fixture -> do
    on <- onTime
    let port = usbTree (route fixture) </> usbPort (route fixture)
    createDirectoryIfMissing True port
    writeFile (port </> "idVendor") "04cb\n"
    writeFile (port </> "idProduct") "ff80\n"
    expectStop (runStock (route fixture) (Pre on))
    cameraReads fixture >>= \observed -> assert (null observed) "a preattached camera received a read"
  withFixture $ \fixture -> do
    on <- onTime
    expectStop (runStock (route fixture) {portWaitNanoseconds = 50000000} (Pre on))
    cameraReads fixture >>= \observed -> assert (null observed) "a missing port received a read"
  withFixture $ \fixture -> do
    on <- onTime
    let camera = workspace (route fixture) </> "private-data/scratch/KD1Close/big3/read-tool/camera-61caa149"
    expectStop (runStock (route fixture) {inputPins = [Pin camera (ExpectedDigest (replicate 64 '0'))]} (Pre on))
    cameraReads fixture >>= \observed -> assert (null observed) "a failed input pin reached USB"
  putStrLn "BIG45 stock fail-fast tests passed"
