-- | Host build admission through the real @host-build@ binary.
module Main (main) where

import Control.Concurrent (forkIO, threadDelay)
import Control.Concurrent.MVar (newEmptyMVar, putMVar, readMVar)
import Control.Exception (IOException, try)
import Control.Monad (forM, forM_, unless)
import qualified Data.ByteString as ByteString
import qualified Data.ByteString.Char8 as ByteString8
import Data.Char (isDigit)
import Data.List (elemIndex, isInfixOf, isPrefixOf)
import Data.Maybe (fromMaybe, isJust, listToMaybe, mapMaybe)
import GHC.IO.Encoding (setForeignEncoding)
import System.Directory (canonicalizePath, createDirectoryIfMissing, doesFileExist, getTemporaryDirectory, listDirectory, makeAbsolute, renameFile)
import System.Environment (getArgs, getEnvironment, getExecutablePath, lookupEnv)
import System.Exit (ExitCode (..), exitFailure)
import System.FilePath (takeDirectory, (</>))
import System.IO (BufferMode (LineBuffering), IOMode (WriteMode), SeekMode (AbsoluteSeek), hClose, hSetBinaryMode, hSetBuffering, openFile, stdout, utf8)
import System.Posix.Files (setFileMode)
import System.Posix.IO (LockRequest (WriteLock), OpenFileFlags (creat), OpenMode (ReadWrite), closeFd, defaultFileFlags, openFd, setLock)
import System.Posix.Process (getProcessID)
import System.Posix.Signals (signalProcess, sigCONT, sigKILL, sigSTOP)
import System.Posix.Types (FileOffset)
import System.Posix.User (getEffectiveUserID)
import System.Process (CreateProcess (..), ProcessHandle, StdStream (CreatePipe, NoStream, UseHandle), createProcess, getPid, getProcessExitCode, proc, waitForProcess)
import System.Timeout (timeout)
import Text.Read (readMaybe)

fakeBazel :: String
fakeBazel = unlines
  [ "#!/bin/sh"
  , "echo \"start $FAKE_NAME $$ $*\" >> \"$FAKE_LOG\""
  , "while IFS=: read -r hierarchy controllers group; do"
  , "  if [ \"$hierarchy\" = 0 ]; then"
  , "    read -r memory < \"/sys/fs/cgroup$group/memory.max\""
  , "    read -r swap < \"/sys/fs/cgroup$group/memory.swap.max\""
  , "    read -r high < \"/sys/fs/cgroup$group/memory.high\""
  , "    echo \"memory $FAKE_NAME $memory $swap\" >> \"$FAKE_LOG\""
  , "    echo \"high $FAKE_NAME $high\" >> \"$FAKE_LOG\""
  , "  fi"
  , "done < /proc/self/cgroup"
  , "while [ ! -e \"$FAKE_RELEASE\" ]; do sleep 0.1; done"
  , "echo \"end $FAKE_NAME\" >> \"$FAKE_LOG\""
  , "exit \"${FAKE_EXIT:-0}\""
  ]

expect :: String -> Bool -> IO Bool
expect name ok = do
  putStrLn ((if ok then "ok   " else "FAIL ") ++ name)
  pure ok

main :: IO ()
main = do
  hSetBuffering stdout LineBuffering
  setForeignEncoding utf8
  arguments <- getArgs
  case arguments of
    "--hold-range" : range -> holdRange 1 range
    "--hold-all" : range -> holdRange 0 range
    [binary] -> makeAbsolute binary >>= run >>= \passed -> unless passed exitFailure
    _ -> ioError (userError "usage: host-build-tests HOST_BUILD | --hold-range LOCK OFFSET READY RELEASE")

-- | A controlled external holder: one byte-range write lock on the shared lock
-- file until @RELEASE@ appears, then the descriptor closes and the lock drops.
holdRange :: FileOffset -> [String] -> IO ()
holdRange size arguments = case arguments of
  [lockPath, offsetText, readyPath, releasePath] ->
    case (readMaybe offsetText :: Maybe FileOffset) of
      Just offset -> do
        createDirectoryIfMissing True (takeDirectory lockPath)
        fd <- openFd lockPath ReadWrite defaultFileFlags {creat = Just 0o600}
        setLock fd (WriteLock, AbsoluteSeek, offset, size)
        getProcessID >>= \pid -> writeFile readyPath (show pid)
        waitRelease releasePath (600 :: Int)
        closeFd fd
      Nothing -> ioError (userError "hold-range: OFFSET is not a file offset")
  _ -> ioError (userError "usage: host-build-tests --hold-range LOCK OFFSET READY RELEASE")

waitRelease :: FilePath -> Int -> IO ()
waitRelease path remaining = do
  released <- doesFileExist path
  if released || remaining <= 0
    then pure ()
    else threadDelay 100_000 >> waitRelease path (remaining - 1)

data Invocation = Invocation
  { invocationProcess :: ProcessHandle
  , invocationStderr :: IO String
  }

run :: FilePath -> IO Bool
run binary = do
  temporary <- getTemporaryDirectory
  base <- fromMaybe temporary <$> lookupEnv "TEST_TMPDIR"
  pid <- getProcessID
  let root = base </> ("host-build-tests-" ++ show pid)
      home = root </> "home"
      bin = root </> "bin"
      logFile = root </> "bazel.log"
  createDirectoryIfMissing True home
  createDirectoryIfMissing True bin
  writeFile (bin </> "bazel") fakeBazel
  setFileMode (bin </> "bazel") 0o755
  writeFile logFile ""
  let hostInfo = root </> "meminfo"
      smallHostInfo = root </> "meminfo-small-host"
  writeMeminfo hostInfo (64 * gib) (64 * gib)
  writeMeminfo smallHostInfo (24 * gib) (24 * gib)
  let cgroupRoot = root </> "cgroup"
  environment <- (\inherited -> ("XM1_HOST_MEMINFO", hostInfo) : ("XM1_HOST_CGROUP_ROOT", cgroupRoot) : inherited) <$> testEnvironment home bin logFile
  let release name = root </> ("release-" ++ name)
      named name extra =
        let overrides = ("FAKE_NAME", name) : ("FAKE_RELEASE", release name) : extra
        in overrides ++ filter ((`notElem` map fst overrides) . fst) environment
      startTargets name extra targets = spawnArgs binary root (named name extra) ("build" : targets)
      start name extra = startTargets name extra ["//fake:target"]
      started name = any (("start " ++ name ++ " ") `isPrefixOf`) . lines <$> readFile' logFile
      startedPid name = do
        entries <- lines <$> readFile' logFile
        pure (listToMaybe [found | line <- entries, "start" : entry : found : _ <- [words line], entry == name])

  writeFile (release "low-storage") ""
  lowStorage <- start "low-storage" [("XM1_STORAGE_MIN_FREE", "999999999999999999999T")]
  lowStorageCode <- waitForProcess (invocationProcess lowStorage)
  lowStorageRan <- started "low-storage"
  storageRefused <- expect "insufficient free space refuses a new build before bazel runs"
    (lowStorageCode == ExitFailure 75 && not lowStorageRan)
  writeFile (release "invalid-reserve") ""
  invalidReserve <- start "invalid-reserve" [("XM1_STORAGE_MIN_FREE", "0")]
  invalidReserveCode <- waitForProcess (invocationProcess invalidReserve)
  invalidReserveRan <- started "invalid-reserve"
  invalidReserveRefused <- expect "an invalid storage reserve cannot authorize a build"
    (invalidReserveCode == ExitFailure 75 && not invalidReserveRan)

  memoryCases <- forM
    [ ("default-memory", [], "12884901888", "8589934592")
    , ("override-memory", [("XM1_HOST_BUILD_MEMORY_MAX", "10G"), ("XM1_HOST_BUILD_SWAP_MAX", "4G")], "10737418240", "4294967296")
    , ("zero-swap", [("XM1_HOST_BUILD_MEMORY_MAX", "8G"), ("XM1_HOST_BUILD_SWAP_MAX", "0")], "8589934592", "0")
    , ("maximum-swap", [("XM1_HOST_BUILD_MEMORY_MAX", "2G"), ("XM1_HOST_BUILD_SWAP_MAX", "32G"), ("XM1_HOST_MEMORY_BUDGET", "4G")], "2147483648", "34359738368")
    ] $ \(name, overrides, memory, swap) -> do
      writeFile (release name) ""
      invocation <- startTargets name (("HOME", root </> ("home-" ++ name)) : overrides) ["//memory:" ++ name]
      code <- waitForProcess (invocationProcess invocation)
      errors <- invocationStderr invocation
      entries <- lines <$> readFile' logFile
      expect (name ++ " enforces RAM and swap for the whole build scope and, with no class history, reserves its RAM cap")
        (code == ExitSuccess && ("memory " ++ name ++ " " ++ memory ++ " " ++ swap) `elem` entries
          && ("\"reserved_memory_bytes\":" ++ memory ++ ",") `isInfixOf` errors)
  invalidMemoryCases <- forM
    [ ("invalid-ram", [("XM1_HOST_BUILD_MEMORY_MAX", "33G")])
    , ("zero-ram", [("XM1_HOST_BUILD_MEMORY_MAX", "0")])
    , ("invalid-swap", [("XM1_HOST_BUILD_SWAP_MAX", "33G")])
    , ("negative-swap", [("XM1_HOST_BUILD_SWAP_MAX", "-1")])
    , ("ram-over-budget", [("XM1_HOST_BUILD_MEMORY_MAX", "5G"), ("XM1_HOST_MEMORY_BUDGET", "4G")])
    , ("budget-over-physical", [("XM1_HOST_MEMORY_BUDGET", "1024T")])
    ] $ \(name, overrides) -> do
      writeFile (release name) ""
      invocation <- start name overrides
      code <- waitForProcess (invocationProcess invocation)
      _ <- invocationStderr invocation
      ran <- started name
      expect (name ++ " refuses a build before bazel runs") (code /= ExitSuccess && not ran)
  let admitted name overrides = do
        writeFile (release name) ""
        invocation <- startTargets name overrides ["//budget:" ++ name]
        code <- waitForProcess (invocationProcess invocation)
        _ <- invocationStderr invocation
        ran <- started name
        pure (code == ExitSuccess && ran)
  overrideAtDefault <- admitted "budget-at-default" [("XM1_HOST_MEMORY_BUDGET", show (56 * gib))]
  overrideAboveDefault <- admitted "budget-above-default" [("XM1_HOST_MEMORY_BUDGET", show (56 * gib + token))]
  overrideBounded <- expect "XM1_HOST_MEMORY_BUDGET may equal but not exceed MemTotal less the 8 GiB host reserve"
    (overrideAtDefault && not overrideAboveDefault)
  atBudget <- admitted "scope-at-default-budget"
    [("XM1_HOST_MEMINFO", smallHostInfo), ("XM1_HOST_BUILD_MEMORY_MAX", show (16 * gib)), ("XM1_HOST_BUILD_SWAP_MAX", "0")]
  overBudget <- admitted "scope-over-default-budget"
    [("XM1_HOST_MEMINFO", smallHostInfo), ("XM1_HOST_BUILD_MEMORY_MAX", show (16 * gib + token)), ("XM1_HOST_BUILD_SWAP_MAX", "0")]
  defaultReserve <- expect "on a 24 GiB host the default budget admits a 16 GiB scope and refuses one token more"
    (atBudget && not overBudget)

  let historyCase name = do
        writeFile (release name) ""
        invocation <- startTargets name [("XM1_HOST_BUILD_MEMORY_MAX", "2G"), ("XM1_HOST_BUILD_SWAP_MAX", "0")] ["//history:repeat"]
        code <- waitForProcess (invocationProcess invocation)
        errors <- invocationStderr invocation
        entries <- lines <$> readFile' logFile
        pure (\reserved -> code == ExitSuccess && ("memory " ++ name ++ " 2147483648 0") `elem` entries
          && ("high " ++ name ++ " " ++ reserved) `elem` entries
          && ("\"reserved_memory_bytes\":" ++ reserved ++ ",") `isInfixOf` errors)
  firstRun <- historyCase "history-first"
  firstReservesClassEstimate <- expect "a new key in a class with recorded peaks reserves the class estimate, not its RAM cap, and sets it as MemoryHigh"
    (firstRun "268435456")
  repeatRun <- historyCase "history-repeat"
  repeatReservesEstimate <- expect "a repeat key reserves 1.25 times its recorded peak in whole tokens, under the same RAM cap"
    (repeatRun "268435456")

  let shortInfo = root </> "meminfo-short"
  writeMeminfo shortInfo (64 * gib) (3 * gib + token - 1024)
  writeFile (release "short") ""
  short <- startTargets "short" [("XM1_HOST_MEMINFO", shortInfo), ("XM1_HOST_BUILD_MEMORY_MAX", "256M")] ["//available:short"]
  threadDelay 2_000_000
  shortEarly <- started "short"
  laneA <- startTargets "lane-a" [] ["//available:lane-a"]
  laneB <- startTargets "lane-b" [] ["//available:lane-b"]
  lanesFree <- (&&) <$> waitFor (started "lane-a") <*> waitFor (started "lane-b")
  shortStillWaiting <- not <$> started "short"
  writeFile (release "lane-a") ""
  writeFile (release "lane-b") ""
  let settled invocation = do
        code <- timeout 20_000_000 (waitForProcess (invocationProcess invocation))
        errors <- maybe (pure "still running") (const (invocationStderr invocation)) code
        pure (code, errors)
  (laneCodes, laneErrors) <- unzip <$> mapM settled [laneA, laneB]
  writeMeminfo shortInfo (64 * gib) (3 * gib + token)
  (shortCode, shortErr) <- settled short
  availableGate <- expect "admission waits while MemAvailable less the 3 GiB live headroom is 1 KiB short of the reservation and admits once it covers it"
    (not shortEarly && shortCode == Just ExitSuccess && "waiting for host RAM" `isInfixOf` shortErr)
  laneless <- expect "a build waiting for memory holds no build lane"
    (lanesFree && shortStillWaiting && all (== Just ExitSuccess) laneCodes)
  unless (availableGate && laneless) (putStrLn (unlines (shortErr : laneErrors)))

  let orderInfo = root </> "meminfo-order"
      orderBudget = [("XM1_HOST_MEMINFO", orderInfo), ("XM1_HOST_MEMORY_BUDGET", "4G"), ("XM1_HOST_BUILD_SWAP_MAX", "0")]
  appendFile (home </> ".cache" </> "xm1-host-memory" </> "history")
    (unlines [show gib ++ "\thost-build build //order:small", show (3 * gib) ++ "\thost-build build //order:large"])
  writeMeminfo orderInfo (64 * gib) (3 * gib)
  writeFile (release "order-large") ""
  large <- startTargets "order-large" (("XM1_HOST_BUILD_MEMORY_MAX", "4G") : orderBudget) ["//order:large"]
  threadDelay 1_000_000
  small <- startTargets "order-small" (("XM1_HOST_BUILD_MEMORY_MAX", "2G") : orderBudget) ["//order:small"]
  threadDelay 2_000_000
  neitherEarly <- not <$> ((||) <$> started "order-large" <*> started "order-small")
  writeMeminfo orderInfo (64 * gib) (64 * gib)
  smallFirst <- waitFor (started "order-small")
  threadDelay 2_000_000
  largeHeld <- not <$> started "order-large"
  writeFile (release "order-small") ""
  orderCodes <- map fst <$> mapM settled [small, large]
  smallestFirst <- expect "before the aging threshold, when both fit, the smaller waiting reservation is admitted first"
    (neitherEarly && smallFirst && largeHeld && all (== Just ExitSuccess) orderCodes)

  let agingInfo = root </> "meminfo-aging"
      agingBudget = [("XM1_HOST_MEMINFO", agingInfo), ("XM1_HOST_MEMORY_BUDGET", "4G"), ("XM1_HOST_BUILD_SWAP_MAX", "0"),
        ("XM1_HOST_ADMISSION_AGING_SECONDS", "1")]
  appendFile (home </> ".cache" </> "xm1-host-memory" </> "history")
    (unlines [show gib ++ "\thost-build build //aging:holder", show gib ++ "\thost-build build //aging:small", show (3 * gib) ++ "\thost-build build //aging:large"])
  writeMeminfo agingInfo (64 * gib) (64 * gib)
  agingHolder <- startTargets "aging-holder" (("XM1_HOST_BUILD_MEMORY_MAX", "2G") : agingBudget) ["//aging:holder"]
  agingHolderStarted <- waitFor (started "aging-holder")
  writeFile (release "aging-large") ""
  agingLarge <- startTargets "aging-large" (("XM1_HOST_BUILD_MEMORY_MAX", "4G") : agingBudget) ["//aging:large"]
  threadDelay 2_500_000
  writeFile (release "aging-small") ""
  agingSmall <- startTargets "aging-small" (("XM1_HOST_BUILD_MEMORY_MAX", "2G") : agingBudget) ["//aging:small"]
  threadDelay 2_000_000
  neitherAdmitted <- not <$> ((||) <$> started "aging-large" <*> started "aging-small")
  writeFile (release "aging-holder") ""
  (agingCodes, agingErrors) <- unzip <$> mapM settled [agingHolder, agingLarge, agingSmall]
  agingStarts <- filter (\name -> name `elem` ["aging-large", "aging-small"]) . concatMap (take 1 . drop 1 . words) . filter ("start " `isPrefixOf`) . lines <$> readFile' logFile
  agedFirst <- expect "a waiter past the aging threshold blocks a newer smaller one that fits until running scopes drain and it is admitted"
    (agingHolderStarted && neitherAdmitted && agingStarts == ["aging-large", "aging-small"] && all (== Just ExitSuccess) agingCodes)
  unless agedFirst (putStrLn (unlines agingErrors))

  let outstandingInfo = root </> "meminfo-outstanding"
      outstandingBudget = [("XM1_HOST_MEMINFO", outstandingInfo), ("XM1_HOST_BUILD_MEMORY_MAX", "2G"), ("XM1_HOST_BUILD_SWAP_MAX", "0")]
      memoryRecords = home </> ".cache" </> "xm1-host-memory"
      scopeUsage :: Integer -> Integer -> IO ()
      scopeUsage current swap = do
        names <- listDirectory memoryRecords
        forM_ [name | name <- names, "scope-" `isPrefixOf` name, '.' `notElem` name] $ \name -> do
          record <- lines <$> readFile' (memoryRecords </> name)
          case record of
            [_, _, group, _] -> do
              let directory = cgroupRoot ++ group
                  counter file value = writeFile (directory </> file ++ ".tmp") (show value) >> renameFile (directory </> file ++ ".tmp") (directory </> file)
              createDirectoryIfMissing True directory
              counter "memory.current" current
              counter "memory.swap.current" swap
            _ -> pure ()
  appendFile (memoryRecords </> "history")
    (unlines [show (2 * gib) ++ "\thost-build build //outstanding:held", show (2 * gib) ++ "\thost-build build //outstanding:new"])
  writeMeminfo outstandingInfo (64 * gib) (5 * gib)
  outstandingHeld <- startTargets "outstanding-held" outstandingBudget ["//outstanding:held"]
  heldStarted <- waitFor (started "outstanding-held")
  scopeUsage 0 0
  writeFile (release "outstanding-new") ""
  outstandingNew <- startTargets "outstanding-new" outstandingBudget ["//outstanding:new"]
  threadDelay 2_000_000
  newEarly <- started "outstanding-new"
  scopeUsage gib gib
  newAdmitted <- waitFor (started "outstanding-new")
  writeFile (release "outstanding-held") ""
  outstandingCodes <- map fst <$> mapM settled [outstandingNew, outstandingHeld]
  outstandingGate <- expect "an admitted scope below its reservation blocks a new one MemAvailable less the live headroom covers, until its RAM plus swap reaches its reservation"
    (heldStarted && not newEarly && newAdmitted && all (== Just ExitSuccess) outstandingCodes)

  first <- start "first" []
  firstStarted <- waitFor (started "first")
  second <- start "second" []
  secondStarted <- waitFor (started "second")
  third <- start "third" []
  threadDelay 1_500_000
  thirdEarly <- started "third"
  writeFile (release "first") ""
  firstCode <- waitForProcess (invocationProcess first)
  firstErr <- invocationStderr first
  thirdStarted <- waitFor (started "third")
  secondStillRunning <- maybe (pure False) running =<< startedPid "second"
  writeFile (release "second") ""
  writeFile (release "third") ""
  secondCode <- waitForProcess (invocationProcess second)
  secondErr <- invocationStderr second
  thirdCode <- waitForProcess (invocationProcess third)
  _ <- invocationStderr third
  overlapped <- expect "two builds overlap and a third waits until a lane is released"
    (firstStarted && secondStarted && not thirdEarly && thirdStarted && secondStillRunning)
  passed <- expect "all three builds pass with passed verdicts"
    (firstCode == ExitSuccess && secondCode == ExitSuccess && thirdCode == ExitSuccess
      && "\"verdict\":\"passed\"" `isInfixOf` firstErr && "\"verdict\":\"passed\"" `isInfixOf` secondErr)

  self <- getExecutablePath
  let lockPath = home </> ".cache" </> "xm1-host-build" </> "build.lock"
      laneReady = root </> "lane-ready"
      laneRelease = root </> "lane-release"
  peer <- start "peer" []
  peerStarted <- waitFor (started "peer")

  holder <- start "holder" []
  holderStarted <- waitFor (started "holder")
  writeFile (release "waiter") ""
  waiter <- start "waiter" []
  threadDelay 1_000_000
  getPid (invocationProcess holder) >>= maybe (pure ()) (signalProcess sigKILL)
  _ <- waitForProcess (invocationProcess holder)
  waiterCode <- timeout 20_000_000 (waitForProcess (invocationProcess waiter))
  holderPid <- startedPid "holder"
  holderGone <- waitFor (maybe (pure False) (fmap not . running) holderPid)
  lockKept <- doesFileExist (home </> ".cache" </> "xm1-host-build" </> "build.lock")
  waiterErr <- invocationStderr waiter
  peerAlive <- maybe (pure False) running =<< startedPid "peer"
  released <- expect "killing one holder admits its waiter without stopping the other build"
    (peerStarted && peerAlive && holderStarted && waiterCode == Just ExitSuccess && holderGone && lockKept)
  unless released (putStrLn (show (waiterCode, holderGone, lockKept) ++ "\n" ++ waiterErr))
  writeFile (release "peer") ""
  peerCode <- waitForProcess (invocationProcess peer)
  _ <- invocationStderr peer
  reservedLane <- spawnHolder self root lockPath 1 laneReady laneRelease
  lanePid <- waitForPid laneReady
  laneHeld <- expect "the surviving build exits normally and a lane can be reserved"
    (peerCode == ExitSuccess && lanePid /= Nothing)

  writeFile (release "failing") ""
  failing <- start "failing" [("FAKE_EXIT", "3")]
  failingCode <- waitForProcess (invocationProcess failing)
  failingErr <- invocationStderr failing
  failed <- expect "a failing build keeps bazel's exit status in its failed verdict"
    (failingCode == ExitFailure 3 && "\"verdict\":\"failed\"" `isInfixOf` failingErr && "\"exit_code\":3" `isInfixOf` failingErr)

  writeFile (release "slotted") ""
  slotted <- start "slotted" [("XM1_EMULATOR_SLOT", "1")]
  slottedCode <- waitForProcess (invocationProcess slotted)
  slottedRan <- started "slotted"
  refused <- expect "a caller holding an emulator slot is refused without running bazel"
    (slottedCode == ExitFailure 2 && not slottedRan)

  let readyA = root </> "holder-a-ready"
      releaseA = root </> "holder-a-release"
      readyB = root </> "holder-b-ready"
      releaseB = root </> "holder-b-release"
      diagnosticLog = root </> "diagnostic-stderr"
  holderA <- spawnHolder self root lockPath 0 readyA releaseA
  pidA <- waitForPid readyA
  writeFile (release "diagnostic") ""
  diagnostic <- spawnLogged binary root
    (("FAKE_NAME", "diagnostic") : ("FAKE_RELEASE", release "diagnostic") : environment) diagnosticLog
  firstSeen <- case pidA of
    Just owner -> waitFor (fmap (("pid=" ++ owner) `isInfixOf`) (readFile' diagnosticLog))
    Nothing -> pure False
  threadDelay 3_500_000
  diagnosticEarly <- started "diagnostic"
  diagnosticPid <- getPid (invocationProcess diagnostic)
  maybe (pure ()) (signalProcess sigSTOP) diagnosticPid
  diagnosticStopped <- waitFor $ case diagnosticPid of
    Nothing -> pure False
    Just waiterPid -> do
      status <- readFile' ("/proc/" ++ show waiterPid ++ "/stat")
      pure $ case words (drop 1 (dropWhile (/= ')') status)) of
        state : _ -> state `elem` ["T", "t"]
        _ -> False
  unless diagnosticStopped $ do
    maybe (pure ()) (signalProcess sigCONT) diagnosticPid
    ioError (userError "diagnostic waiter did not stop before the holder handoff")
  writeFile releaseA ""
  _ <- waitForProcess (holderProcess holderA)
  holderB <- spawnHolder self root lockPath 0 readyB releaseB
  pidB <- waitForPid readyB
  maybe (pure ()) (signalProcess sigCONT) diagnosticPid
  changedSeen <- case pidB of
    Just owner -> waitFor (fmap (("pid=" ++ owner) `isInfixOf`) (readFile' diagnosticLog))
    Nothing -> pure False
  stillWaiting <- fmap not (started "diagnostic")
  writeFile releaseB ""
  diagnosticCode <- timeout 20_000_000 (waitForProcess (invocationProcess diagnostic))
  diagnosticErr <- invocationStderr diagnostic
  _ <- waitForProcess (holderProcess holderB)
  canonicalRoot <- canonicalizePath root
  let sampled = mapMaybe reportedPid (lines diagnosticErr)
      context = ("cwd=" ++ canonicalRoot) `isInfixOf` diagnosticErr
      reportedOnce = maybe False (\owner -> length (filter (== owner) sampled) == 1) pidA
      changedInOrder = case (pidA, pidB) of
        (Just previousOwner, Just nextOwner) ->
          maybe False id ((<) <$> elemIndex previousOwner sampled <*> elemIndex nextOwner sampled)
            && previousOwner `notElem` drop 1 (dropWhile (/= nextOwner) sampled)
        _ -> False
  holders <- expect "saturated admission reports an owner handoff without stale holder details"
    (firstSeen && reportedOnce && changedSeen && changedInOrder && stillWaiting
      && not diagnosticEarly && diagnosticCode == Just ExitSuccess && context)
  unless holders (putStrLn diagnosticErr)

  let holderBase = root </> "hb"
      waiterBase = root </> "wb"
      baseLog = root </> "base-stderr"
  baseHolder <- spawnArgs binary root
    (("FAKE_NAME", "base-holder") : ("FAKE_RELEASE", release "base-holder") : environment)
    ["--output_base=" ++ holderBase, "build", "//fake:target"]
  baseHeld <- waitFor (started "base-holder")
  writeFile (release "base-waiter") ""
  baseWaiter <- spawnLoggedArgs binary root
    (("FAKE_NAME", "base-waiter") : ("FAKE_RELEASE", release "base-waiter") : environment)
    ["--output_base=" ++ waiterBase, "build", "//fake:target"] baseLog
  baseReported <- waitFor $ do
    text <- readFile' baseLog
    pure (("output_base=" ++ holderBase) `isInfixOf` text
      && ("command_log=" ++ (holderBase </> "command.log")) `isInfixOf` text)
  writeFile (release "base-holder") ""
  baseHolderCode <- waitForProcess (invocationProcess baseHolder)
  baseWaiterCode <- waitForProcess (invocationProcess baseWaiter)
  baseErr <- invocationStderr baseWaiter
  baseObserved <- expect "an explicit holder output base is named with its existing command.log"
    (baseHeld && baseReported && baseHolderCode == ExitSuccess && baseWaiterCode == ExitSuccess
      && "\"verdict\":\"passed\"" `isInfixOf` baseErr)

  let unavailableBase testCase = do
        let (name, argumentBase) = case testCase of
              OverBoundBase -> ("over", replicate 600 'x')
              CutBaseArgument -> ("cut", replicate 5000 'y')
              ControlByteBase -> ("control", root </> "diagnostic\nbase")
              NonAsciiBase -> ("unicode", root </> "diagnostic-\x00e9")
            holderName = name ++ "-holder"
            waiterName = name ++ "-waiter"
            diagnosticPath = root </> (name ++ "-stderr")
        externalHolder <- spawnArgs binary root
          (("FAKE_NAME", holderName) : ("FAKE_RELEASE", release holderName) : environment)
          ["--output_base=" ++ argumentBase, "build", "//fake:target"]
        held <- isJust <$> awaitWhileRunning [invocationProcess externalHolder] (do
          runningHolder <- started holderName
          pure (if runningHolder then Just () else Nothing))
        owner <- getPid (invocationProcess externalHolder)
        writeFile (release waiterName) ""
        externalWaiter <- spawnLoggedArgs binary root
          (("FAKE_NAME", waiterName) : ("FAKE_RELEASE", release waiterName) : environment)
          ["build", "//fake:target"] diagnosticPath
        decision <- case owner of
          Nothing -> pure Nothing
          Just holderOwner -> awaitWhileRunning [invocationProcess externalHolder, invocationProcess externalWaiter] $ do
            text <- readFile' diagnosticPath
            early <- started waiterName
            pure $ if early then Just False else listToMaybe
              [ "output_base=unavailable" `isInfixOf` line
              | line <- lines text, reportedPid line == Just (show holderOwner) ]
        let unavailable = decision == Just True
        writeFile (release holderName) ""
        holderCode <- waitForProcess (invocationProcess externalHolder)
        externalWaiterCode <- waitForProcess (invocationProcess externalWaiter)
        diagnosticText <- invocationStderr externalWaiter
        let observed = held && unavailable && holderCode == ExitSuccess
              && externalWaiterCode == ExitSuccess && not ("command_log=" `isInfixOf` diagnosticText)
        unless observed $ putStrLn (unlines
          [ name ++ ": held=" ++ show held ++ " unavailable=" ++ show unavailable
              ++ " holder=" ++ show holderCode ++ " waiter=" ++ show externalWaiterCode
              ++ " command_log=" ++ show ("command_log=" `isInfixOf` diagnosticText)
          , diagnosticText ])
        expect (name ++ " output base stays unavailable without changing admission") observed
  boundaries <- mapM unavailableBase [OverBoundBase, CutBaseArgument, ControlByteBase, NonAsciiBase]
  writeFile laneRelease ""
  _ <- waitForProcess (holderProcess reservedLane)
  let legacyReady = root </> "legacy-ready"
      legacyRelease = root </> "legacy-release"
  (_, _, _, legacy) <- createProcess
    (proc self ["--hold-all", lockPath, "0", legacyReady, legacyRelease])
    { cwd = Just root, std_out = NoStream, std_err = NoStream }
  legacyPid <- waitForPid legacyReady
  writeFile (release "legacy-waiter") ""
  legacyWaiter <- start "legacy-waiter" []
  threadDelay 1_500_000
  legacyEarly <- started "legacy-waiter"
  writeFile legacyRelease ""
  legacyCode <- waitForProcess (invocationProcess legacyWaiter)
  _ <- invocationStderr legacyWaiter
  _ <- waitForProcess legacy
  legacyCompatible <- expect "a legacy whole-file lock blocks both build lanes"
    (legacyPid /= Nothing && not legacyEarly && legacyCode == ExitSuccess)
  pure (and ([storageRefused, invalidReserveRefused, overrideBounded, defaultReserve, firstReservesClassEstimate, repeatReservesEstimate, availableGate, laneless, smallestFirst, agedFirst, outstandingGate, overlapped, passed, laneHeld, released, failed, refused, holders, baseObserved, legacyCompatible] ++ boundaries ++ memoryCases ++ invalidMemoryCases))

data UnavailableOutputBase = OverBoundBase | CutBaseArgument | ControlByteBase | NonAsciiBase

spawnArgs :: FilePath -> FilePath -> [(String, String)] -> [String] -> IO Invocation
spawnArgs binary root environment arguments = spawnWith CreatePipe binary root environment arguments

spawnLogged :: FilePath -> FilePath -> [(String, String)] -> FilePath -> IO Invocation
spawnLogged binary root environment = spawnLoggedArgs binary root environment ["build", "//fake:target"]

spawnLoggedArgs :: FilePath -> FilePath -> [(String, String)] -> [String] -> FilePath -> IO Invocation
spawnLoggedArgs binary root environment arguments logPath = do
  handle <- openFile logPath WriteMode
  invocation <- spawnWith (UseHandle handle) binary root environment arguments
  pure invocation { invocationStderr = hClose handle >> readFile' logPath }

-- | A child's stderr is drained in its own thread: a lazy read whose handle
-- becomes unreachable is closed by the collector, and the child's next write
-- then fails with EPIPE.
spawnWith :: StdStream -> FilePath -> FilePath -> [(String, String)] -> [String] -> IO Invocation
spawnWith stderrStream binary root environment arguments = do
  (_, _, err, handle) <- createProcess (proc binary arguments)
    { env = Just environment, cwd = Just root, std_err = stderrStream }
  case err of
    Just pipe -> do
      captured <- newEmptyMVar
      _ <- forkIO $ do
        hSetBinaryMode pipe True
        contents <- ByteString.hGetContents pipe
        putMVar captured (ByteString8.unpack contents)
      pure (Invocation handle (readMVar captured))
    Nothing -> pure (Invocation handle (pure ""))

data Holder = Holder
  { holderProcess :: ProcessHandle
  }

spawnHolder :: FilePath -> FilePath -> FilePath -> FileOffset -> FilePath -> FilePath -> IO Holder
spawnHolder self root lockPath offset readyPath releasePath = do
  (_, _, _, handle) <- createProcess
    (proc self ["--hold-range", lockPath, show offset, readyPath, releasePath])
    { cwd = Just root, std_out = NoStream, std_err = NoStream }
  pure (Holder handle)

waitForPid :: FilePath -> IO (Maybe String)
waitForPid path = go (100 :: Int)
  where
    go 0 = readyPid path
    go remaining = do
      found <- readyPid path
      case found of
        Just pid -> pure (Just pid)
        Nothing -> threadDelay 100_000 >> go (remaining - 1)

readyPid :: FilePath -> IO (Maybe String)
readyPid path = do
  exists <- doesFileExist path
  if not exists
    then pure Nothing
    else do
      text <- readFile' path
      let digits = takeWhile isDigit text
      pure (if null digits then Nothing else Just digits)

reportedPid :: String -> Maybe String
reportedPid line = do
  rest <- after "holder pid=" line
  let digits = takeWhile isDigit rest
  if null digits then Nothing else Just digits

after :: String -> String -> Maybe String
after needle text
  | needle `isPrefixOf` text = Just (drop (length needle) text)
  | null text = Nothing
  | otherwise = after needle (drop 1 text)

waitFor :: IO Bool -> IO Bool
waitFor condition = go (100 :: Int)
  where
    go 0 = condition
    go remaining = do
      satisfied <- condition
      if satisfied then pure True else threadDelay 100_000 >> go (remaining - 1)

awaitWhileRunning :: [ProcessHandle] -> IO (Maybe a) -> IO (Maybe a)
awaitWhileRunning processes observation = do
  event <- observation
  case event of
    Just _ -> pure event
    Nothing -> do
      exits <- mapM getProcessExitCode processes
      if any isJust exits then pure Nothing
      else threadDelay 100_000 >> awaitWhileRunning processes observation

readFile' :: FilePath -> IO String
readFile' path = do
  text <- readFile path
  length text `seq` pure text

gib, token :: Integer
gib = 1024 * 1024 * 1024
token = 256 * 1024 * 1024

-- | A meminfo file for @XM1_HOST_MEMINFO@, replaced atomically.
writeMeminfo :: FilePath -> Integer -> Integer -> IO ()
writeMeminfo path total available = do
  writeFile (path ++ ".tmp") (unlines
    ["MemTotal: " ++ show (total `div` 1024) ++ " kB", "MemAvailable: " ++ show (available `div` 1024) ++ " kB"])
  renameFile (path ++ ".tmp") path

-- | Fake bazel first on PATH, a private HOME for the lock, and the user
-- manager's bus so systemd-run is reachable from the pruned test environment.
testEnvironment :: FilePath -> FilePath -> FilePath -> IO [(String, String)]
testEnvironment home bin logFile = do
  inherited <- getEnvironment
  uid <- getEffectiveUserID
  let runtime = "/run/user/" ++ show uid
      path = maybe bin ((bin ++ ":") ++) (lookup "PATH" inherited)
      keep name value environment =
        if any ((== name) . fst) environment then environment else (name, value) : environment
      dropped = ["HOME", "PATH", "XM1_EMULATOR_SLOT", "XM1_HOST_BUILD", "XM1_STORAGE_MIN_FREE", "XM1_HOST_MEMORY_BUDGET", "XM1_HOST_MEMINFO", "XM1_HOST_CGROUP_ROOT",
        "XM1_HOST_BUILD_MEMORY_MAX", "XM1_HOST_BUILD_SWAP_MAX", "XM1_EMULATOR_MEMORY_MAX", "XM1_EMULATOR_SWAP_MAX",
        "XM1_NATIVE_MEMORY_MAX", "XM1_NATIVE_SWAP_MAX", "XM1_STORAGE_ACCOUNTING_CONFIG", "XM1_STORAGE_ACCOUNTING_STATE", "XM1_STORAGE_ACCOUNTING_TOOL",
        "XM1_HOST_ADMISSION_AGING_SECONDS"]
  pure $ ("HOME", home) : ("PATH", path) : ("FAKE_LOG", logFile) : ("XM1_STORAGE_MIN_FREE", "1")
    : filter ((`notElem` dropped) . fst)
      (keep "XDG_RUNTIME_DIR" runtime (keep "DBUS_SESSION_BUS_ADDRESS" ("unix:path=" ++ runtime ++ "/bus") inherited))

-- | Whether a process exists and is not a zombie.
running :: String -> IO Bool
running pid = do
  status <- try (readFile' ("/proc" </> pid </> "stat")) :: IO (Either IOException String)
  pure $ case status of
    Right text | state : _ <- words (drop 1 (dropWhile (/= ')') text)) -> state /= "Z"
    Right _ -> True
    Left _ -> False
