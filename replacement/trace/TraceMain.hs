{-# LANGUAGE LambdaCase #-}
module Main (main) where

import qualified ArmElf as E
import Control.Monad (unless, when)
import Data.Aeson (eitherDecodeStrict', encode)
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import Data.Maybe (fromMaybe)
import qualified FujiAF.FirstStage as F
import Replacement.Trace.Compare
import Replacement.Trace.Decode
import Replacement.Trace.Expect
import Replacement.Trace.PanicGate
import Replacement.Trace.Plan
import System.Directory (doesFileExist)
import Replacement.Trace.LiveView
import System.Environment (getArgs)
import System.Exit (ExitCode (..), die, exitWith)
import System.IO (hPutStrLn, hSetEncoding, stderr, stdout, utf8)

usage :: String
usage = unlines
  [ "trace-tool plan SYMBOLS OUT_PLAN_JSON [--scope minimal|full] [--resume-from WINDOW]"
  , "  minimal: only what the booted image cannot tell (no stock tables, log store header only); full (default): all"
  , "trace-tool decode SYMBOLS FUNCTION_RANGES_TSV REPO_ROOT OUT_JSON [--pass N] [--sites SITES_JSON] [--image SD_RAM_IMAGE] [--expected EXPECTED_JSON --stop NAME[,NAME...] [--route NAME]] CAPTURE_DIR PLAN_JSON [CAPTURE_DIR PLAN_JSON ...]"
  , "  captures are one boot's attaches (stops) in order; each stop decodes on its own under stops, and each merged window comes from the latest stop holding it"
  , "  --expected: the route stop each capture is, one name for the latest capture or one per capture in order: the refusal sites that fired (latest) are checked against the latest name's set, each named capture's heap break against its stop's, two consecutive captures of the same name (two reads of one stop with no key between) must count every guard site equally, and a site with rows (the charger guard) is held per interval between consecutive named captures by the row of the charge label each read names (from stock's strobe state), its cumulative range checked at the first named capture"
  , "  exit status 3 when the unit halted or panicked or a CPU exception was recorded at any stop (C1 HALTED / C1 PANIC / CPU EXCEPTION lines first, then the operator's instruction), or anything UNEXPECTED is present (a site outside the expected set, a count outside every scenario input's range, a row site's change between two named captures outside its row's bound, a kept record whose caller or descriptor is not among the site's fixed ones, a guard count that changed between two reads of one stop, a full refusal area, a core's trace rejected count above the expected 0 at any capture, a heap break more than 0x1000 above the emulator's, task 1's stack low end touched, a handler mark above 3,072 B; finish the read, full plan once, then end the session), or the session stops now (STOP NOW: a handler mark of the whole 4,096 B area, a nest reached its bottom: battery removal without finishing the read); the FIFO-control guard 0x0397 is optional with no count limit"
  , "  the handler line gives core 0's mark and its reading: up to 2,528 B predicted (the priority-10 handler on the scanout chain at level 2), above it and up to 3,072 B a third level joined (reported, not a stop), above 3,072 B UNEXPECTED, the whole 4,096 B area STOP NOW; a mark never comes down, so a rise between stops is no event"
  , "trace-tool expect DECODED_JSON ROUTE STOP OUT_EXPECTED_JSON [--events N] [--label SCENARIO_INPUT [--allow SITE=MIN..MAX ...] [--row SITE=MIN..MAX[,per=N/SECONDS][,leaving=N][,pending=STATE+N] ...] [--note TEXT]]"
  , "  the refusal sites a decoded emulator capture fired per core (the FIFO-control guard 0x0397 apart), with counts, the callers and descriptors of their kept records (fixed: a body record with another is UNEXPECTED), its heap break and rejected 0, as route ROUTE stop STOP; added to OUT if it exists (replacing that route and stop); warns when the emulator capture itself rejected calls"
  , "  --events: the event sequences (e.g. PLAY sequences) between the route's previous stop and this one, for the rows (default 0)"
  , "  --label: the capture is of one scenario input the body's state leaves open (charge-done, charge-not-done: the labels the decoder names from stock's strobe state): it is merged into that route and stop's labelled entry, replacing only this label's ranges, rows and note; each site allows its count under this label (0 under a label that did not fire it), and decode --expected names the labels whose range a body count is in, a count outside every range being UNEXPECTED"
  , "  --allow: the site's range under this label is MIN..MAX (a bound from the code) instead of the capture's count; refused when the capture's own count lies outside it"
  , "  --row: the site's bound under this label between two reads: MIN..MAX per event sequence; per=N/SECONDS: at most N per SECONDS of read clock with no event (N per interval when the clock is emulated); leaving=N: N more once when the interval ends under another label; pending=STATE+N: N more when the interval's first read shows strobe state STATE"
  , "  --note: a note on this label's captures (e.g. that they cover the route only partly)"
  , "trace-tool compare EMULATOR_JSON BODY_JSON OUT_JSON"
  , "trace-tool panic-gate ELF OUT_JSON [--entry SYMBOL ...]"
  , "  walks the linked ELF's direct calls from the trace's normal-operation entries (and each --entry symbol); fails when one reaches a panic or a transfer the walk cannot follow"
  , "trace-tool live-view PLAN_JSON CAPTURE_DIR"
  , "  stock's live-view pool and words per pass of a read-ram capture of a plan that reads them, found by address (HOLD / ROTATE, displayed buffer, completion lag, frame rate from the refills over the journal's read times, changes from pass to pass); information only"
  , "trace-tool insert-live-view PLAN_JSON OUT_PLAN_JSON [--after N]"
  , "  the plan with stock's live-view pool and words inserted after its first N windows (default: at the end), one window each" ]

symbolsFrom :: FilePath -> IO [F.Symbol]
symbolsFrom path = B.readFile path >>= either die pure . F.parseSymbols

main :: IO ()
main = hSetEncoding stdout utf8 >> getArgs >>= \case
  "panic-gate" : elfPath : out : options -> do
    extra <- either die pure (entryOptions options)
    elf <- B.readFile elfPath >>= either (die . ((elfPath ++ ": ") ++)) pure . E.parseElf
    let result = panicGate elf (normalEntries ++ map exactEntry extra)
    L.writeFile out (encode (gateJson result))
    putStrLn ("panic-gate: " ++ show (gateReached result) ++ " functions reached from " ++ show (length [() | (_, _ : _) <- gateRoots result]) ++ " linked entries; "
      ++ show (length (gatePanics result)) ++ " panic path(s), " ++ show (length (gateIndirect result)) ++ " unfollowed transfer(s)")
    mapM_ (\r -> putStrLn ("  panic: " ++ concatMap (++ " -> ") (init (reachedPath r)) ++ reachedName r)) (gatePanics result)
    mapM_ (\(name, _, why) -> putStrLn ("  unfollowed: " ++ name ++ ": " ++ why)) (gateIndirect result)
    unless (gatePassed result) (die "panic-gate: failed")
  "plan" : symbolsPath : out : options -> do
    (scope, resume) <- either die pure (planOptions options (PlanFull, Nothing))
    symbols <- symbolsFrom symbolsPath
    full <- either die pure (planWindows scope symbols)
    windows <- either die pure (maybe (Right full) (`resumePlan` full) resume)
    B.writeFile out (renderPlan windows)
    putStrLn ("plan: " ++ show (length windows) ++ " windows, " ++ show (sum (map windowBytes windows)) ++ " bytes, at most "
      ++ show (maxRequests `div` length windows) ++ " passes per read-ram run")
  "decode" : symbolsPath : ranges : root : out : options -> do
    (DecodeOptions pass sites imagePath expectedPath stop route, pairs) <- either die pure (decodeOptions options (DecodeOptions 0 Nothing Nothing Nothing Nothing Nothing))
    symbols <- symbolsFrom symbolsPath
    sources <- mapM (\(directory, planPath) -> do
      match <- B.readFile planPath >>= either (die . ((planPath ++ ": ") ++)) pure . matchPlan symbols
      readSource directory match) pairs
    full <- case map (matchFull . sourceMatch) sources of
      first : others | all (== first) others -> pure first
      _ -> die "the captures' plans come from different plan scopes"
    resolution <- loadResolution symbols ranges root sites
    image <- traverse B.readFile imagePath
    decoded <- either die pure (decodeSources resolution symbols image full pass sources)
    let decodedValue = decodedJson decoded
    checked <- case (expectedPath, stop) of
      (Just path, Just names) -> do
        entries <- B.readFile path >>= either (die . ((path ++ ": ") ++)) pure . parseExpected
        let stopNames = splitOn names
            lastIndex = length sources - 1
        named <- case stopNames of
          [name] -> pure [(lastIndex, name)]
          _ | length stopNames == length sources -> pure (zip [0 ..] stopNames)
          _ -> die ("--stop names one stop for the latest capture or one per capture (" ++ show (length sources) ++ ")")
        selected <- either (die . ((path ++ ": ") ++)) pure (mapM (\(k, name) -> (,) k <$> selectExpected name route entries) named)
        latest <- maybe (die "no stop names the latest capture") pure (lookup lastIndex selected)
        check <- either die pure (checkGuards selected latest decodedValue)
        heap <- either die pure (checkHeap selected decodedValue)
        pure (Just (withHeapCheck path heap (withGuardCheck path latest check decodedValue), check, heap))
      (Nothing, Nothing) -> pure Nothing
      _ -> die "--expected and --stop go together"
    L.writeFile out (encode (maybe decodedValue (\(v, _, _) -> v) checked))
    mapM_ putStrLn (decodedTerminal decoded)
    putStrLn ("decode: " ++ show (length full - length (decodedMissing decoded)) ++ " of " ++ show (length full)
      ++ " windows from " ++ show (length sources) ++ " captures, " ++ show (length (decodedEvents decoded)) ++ " records, "
      ++ show (length (decodedMissing decoded)) ++ " missing")
    mapM_ putStrLn (decodedLiveView decoded)
    mapM_ putStrLn (decodedHandlerLine decoded)
    heapUnexpected <- case checked of
      Just (_, check, heap) -> do
        putStrLn ("expected guards: " ++ show (length (checkUnexpected check)) ++ " unexpected, " ++ show (length (checkOver check)) ++ " over expected")
        mapM_ (putStrLn . ("expected guards: " ++) . fst) (checkMatches check)
        mapM_ (putStrLn . ("expected guards: interval " ++) . fst) (checkIntervals check)
        mapM_ putStrLn [a | Just a <- map heapRowAlert heap]
        pure (any (maybe False (const True) . heapRowAlert) heap)
      Nothing -> pure False
    if decodedStopNow decoded
      then putStrLn "STOP NOW: a handler mark of the whole 4,096 B area (a nest reached its bottom), or the UI's startup mode at 8 (the firmware-update screen); the alerts name it: battery removal now, without finishing the read"
      else when (decodedUnexpected decoded) (putStrLn "UNEXPECTED: task 1's stack low end touched, a handler mark above 3,072 B, or the lens link refused or open (the alerts name it): finish the read, full plan once, then end the session")
    when (not (null (decodedTerminal decoded)) || decodedUnexpected decoded || heapUnexpected || maybe False (\(_, check, _) -> guardUnexpected check) checked)
      (exitWith (ExitFailure 3))
  "expect" : decodedPath : route : stop : out : options -> do
    (events, label, rows, intervalRows, note) <- either die pure (expectOptions options)
    decoded <- B.readFile decodedPath >>= either (die . ((decodedPath ++ ": ") ++)) pure . eitherDecodeStrict'
    entry <- either (die . ((decodedPath ++ ": ") ++)) pure
      ((\e -> e { expectedEvents = events, expectedRows = intervalRows, expectedNotes = maybe [] (\n -> [(fromMaybe "" label, n)]) note }) <$> expectFrom route stop decoded)
    rejected <- either (die . ((decodedPath ++ ": ") ++)) pure (rejectedCalls decoded)
    mapM_ (\(k, core, n) -> hPutStrLn stderr ("expect: WARNING the emulator capture's core " ++ show core ++ " rejected " ++ show n
      ++ " normal-operation call(s) at capture " ++ show k ++ "; the expected value stays 0")) [r | r@(_, _, n) <- rejected, n > 0]
    exists <- doesFileExist out
    entries <- if exists then B.readFile out >>= either (die . ((out ++ ": ") ++)) pure . parseExpected else pure []
    merged <- either (die . ((decodedPath ++ ": ") ++)) pure (maybe (Right (mergeExpected entry entries)) (\l -> mergeLabelled l rows entry entries) label)
    B.writeFile out (renderExpected merged)
    putStrLn ("expect: route " ++ route ++ " stop " ++ stop ++ maybe "" (" scenario input " ++) label ++ ", " ++ show (length (expectedSites entry)) ++ " site(s) fired")
  ["compare", emulator, body, out] -> do
    let load path = B.readFile path >>= either (die . ((path ++ ": ") ++)) pure . eitherDecodeStrict'
    e <- load emulator
    b <- load body
    L.writeFile out (encode (compareRuns e b))
  ["live-view", planPath, captureDir] -> do
    plan <- B.readFile planPath >>= either (die . ((planPath ++ ": ") ++)) pure . parsePlan
    samples <- liveViewPasses plan captureDir
    when (null samples) (die (captureDir ++ ": no live-view window of " ++ planPath ++ " read"))
    mapM_ putStrLn
      [ "live view at pass " ++ show p ++ ": " ++ sampleText s ++ "; " ++ lagText before s
          ++ maybe "" (\b -> "; " ++ changeText ("pass " ++ show (p - 1) ++ " and this one") b s) before
          ++ concat ["; " ++ t ++ " since pass " ++ show (p - 1) | Just b <- [before], Just t <- [frameRateText b s]]
      | (p, s, before) <- zip3 [0 :: Int ..] samples (Nothing : map Just samples) ]
  "insert-live-view" : inPath : outPath : options -> do
    plan <- B.readFile inPath >>= either (die . ((inPath ++ ": ") ++)) pure . parsePlan
    after <- case options of
      [] -> pure (length plan)
      ["--after", n] | [(value, "")] <- reads n, value >= 0, value <= length plan -> pure value
      _ -> die usage
    when (any (\(_, a, _, _) -> a `elem` map liveAddress liveViewWindows) plan) (die (inPath ++ ": the plan already reads a live-view window"))
    let rows = [(a, n, p) | (_, a, n, p) <- plan]
        live = [(liveAddress w, liveBytes w, livePurpose w) | w <- liveViewWindows]
    B.writeFile outPath (renderRows (take after rows ++ live ++ drop after rows))
    putStrLn ("insert-live-view: " ++ show (length live) ++ " windows after the first " ++ show after ++ " of " ++ show (length plan))
  _ -> die usage
  where
    planOptions options acc@(scope, resume) = case options of
      [] -> Right acc
      "--scope" : "full" : rest -> planOptions rest (PlanFull, resume)
      "--scope" : "minimal" : rest -> planOptions rest (PlanMinimal, resume)
      "--resume-from" : n : rest | [(i, "")] <- reads n -> planOptions rest (scope, Just i)
      _ -> Left usage
    decodeOptions options acc = case options of
      "--pass" : n : rest | [(p, "")] <- reads n, p >= 0 -> decodeOptions rest acc { optionPass = p }
      "--sites" : path : rest -> decodeOptions rest acc { optionSites = Just path }
      "--image" : path : rest -> decodeOptions rest acc { optionImage = Just path }
      "--expected" : path : rest -> decodeOptions rest acc { optionExpected = Just path }
      "--stop" : name : rest -> decodeOptions rest acc { optionStop = Just name }
      "--route" : name : rest -> decodeOptions rest acc { optionRoute = Just name }
      pairs@(_ : _ : _) | even (length pairs) -> Right (acc, chunk pairs)
      _ -> Left usage
    chunk (a : b : rest) = (a, b) : chunk rest
    chunk _ = []
    splitOn text = case break (== ',') text of
      (name, _ : rest) -> name : splitOn rest
      (name, []) -> [name]
    expectOptions options = case options of
      "--events" : n : rest | [(value, "")] <- reads n, value >= 0 -> (\(_, l, a, r, t) -> (value, l, a, r, t)) <$> expectOptions rest
      [] -> Right (0, Nothing, [], [], Nothing)
      "--label" : name : rest | not (null name) -> (\(a, r, t) -> (0, Just name, a, r, t)) <$> labelOptions name rest
      _ -> Left usage
    labelOptions name options = case options of
      [] -> Right ([], [], Nothing)
      "--allow" : row : rest
        | (site@(_ : _), '=' : range) <- break (== '=') row, (lo, '.' : '.' : hi) <- break (== '.') range
        , [(low, "")] <- reads lo, [(high, "")] <- reads hi -> (\(a, r, t) -> ((site, low, high) : a, r, t)) <$> labelOptions name rest
      "--row" : text : rest -> do
        row <- rowFromText name text
        (\(a, r, t) -> (a, row : r, t)) <$> labelOptions name rest
      "--note" : text : rest -> (\(a, r, _) -> (a, r, Just text)) <$> labelOptions name rest
      _ -> Left usage
    entryOptions options = case options of
      [] -> Right []
      "--entry" : name : rest -> (name :) <$> entryOptions rest
      _ -> Left usage

data DecodeOptions = DecodeOptions
  { optionPass :: Int, optionSites, optionImage, optionExpected, optionStop, optionRoute :: Maybe String }
