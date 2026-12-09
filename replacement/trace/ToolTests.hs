{-# LANGUAGE OverloadedStrings #-}
-- | The read plan, decoder and compare mode against synthetic `XM1_TRACE` images that
-- `fixture.rs` wrote with the crate's own host writer, laid into synthetic `read-ram` captures.
module Main (main) where

import Control.Monad (unless, when)
import Data.Aeson (Value (..), eitherDecodeStrict', encode, toJSON)
import qualified Data.Aeson.Key as K
import qualified Data.Aeson.KeyMap as KM
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import qualified Data.ByteString.Lazy as L
import Data.Bits (shiftR, (.&.))
import Data.IORef
import qualified Data.Vector as V
import Data.Word (Word32)
import qualified Emulation.Sha256 as S
import qualified FujiAF.FirstStage as F
import qualified Replacement.FixedImage.Layout as FL
import Replacement.Trace.Compare
import Replacement.Trace.Decode
import Replacement.Trace.Plan
import System.Directory (createDirectoryIfMissing)
import System.Environment (getArgs, getEnv)
import System.Exit (exitFailure)
import System.FilePath ((</>))

symbolsText :: [(Word32, Word32, String)] -> B.ByteString
symbolsText rows = C.unlines [C.pack (hex address ++ " " ++ hex size ++ " D " ++ name) | (address, size, name) <- rows]
  where hex v = drop 2 (hex8 v)

imageSymbols :: [(Word32, Word32, String)]
imageSymbols =
  [ (0x00aca420, 0, "__fixed_body_start"), (0x00bdf8c0, 0x14, "rb_unit_halt_record"), (0x00bdf8d4, 0x0c, "rb_heap_halt_record")
  , (0x00bdfdd8, 0x78, "rb_render_frame_record"), (0x00be6638, 8, "XM1_SACLAC_SELECTION_HALT"), (0x00bf0000, 0x6140, "XM1_TRACE") ]

parsed :: [(Word32, Word32, String)] -> [F.Symbol]
parsed rows = either error id (F.parseSymbols (symbolsText rows))

le32 :: Word32 -> B.ByteString
le32 v = B.pack [fromIntegral (v `shiftR` (8 * i) .&. 0xff) | i <- [0 .. 3]]

-- | The bytes a camera running this trace image would return for each window.
content :: B.ByteString -> Window -> B.ByteString
content trace w = B.take (windowBytes w) (B.drop offset region)
  where
    (regionBase, region) = case windowRole w of
      Flag -> (flagAddress, le32 1)
      BankRecord -> (0x00aca400, B.concat (map le32 [FL.recordMagic, 0x00aca400, 0x0011b6a8, 0xdeadbeef, 0x5ca1ab1e, 0x00be5aa8, 0x00bf1640, 0]))
      HaltRecord "rb_unit_halt_record" -> (0x00bdf8c0, le32 0x4c484252 <> B.replicate 16 0)
      HaltRecord _ -> (windowAddress w, B.replicate (windowBytes w) 0)
      HeapBreak -> (heapBreakAddress, le32 0x00a00000)
      BootLog -> (bootLogAddress, B.replicate bootLogBytes 0)
      LogHeader -> (logStoreAddress, C.pack "syslog Ver 2.3" <> B.replicate 14 0 <> B.pack [0xfc, 0x1f, 0x33, 0x03] <> B.replicate 20 0)
      Tick -> (tickAddress, le32 1234)
      LogSlots -> (logStoreAddress + 0x34, B.replicate 16 7 <> B.replicate (logStoreBytes - 0x34 - 16) 0)
      _ -> (0x40bf0000, trace)
    offset = fromIntegral (windowAddress w - regionBase)

-- | A read-ram output directory holding pass 0 of the windows `keep` admits, journaled.
capture :: FilePath -> B.ByteString -> [Window] -> (Window -> Bool) -> IO FilePath
capture directory trace windows keep = do
  createDirectoryIfMissing True (directory </> "ram")
  lines' <- mapM write (filter keep windows)
  B.writeFile (directory </> "journal.v1") (B.concat lines')
  pure directory
  where
    write w = do
      let bytes = content trace w
      B.writeFile (directory </> captureName 0 (windowAddress w)) bytes
      pure (C.pack (show (1 :: Int, "camera" :: String, "99" :: String, "ram-read" :: String,
        "pass=0;index=" ++ show (windowIndex w) ++ ";address=" ++ hex8 (windowAddress w) ++ ";length=" ++ show (windowBytes w)
        ++ ";purpose=" ++ windowPurpose w ++ ";sha256=" ++ S.sha256Hex (S.sha256 bytes)) ++ "\n"))

field :: String -> Value -> Value
field name (Object o) = maybe Null id (KM.lookup (K.fromString name) o)
field _ _ = Null

array :: Value -> [Value]
array (Array a) = V.toList a
array _ = []

text :: Value -> String
text (String s) = show s
text v = show v

main :: IO ()
main = do
  [emulatorPath, bodyPath, overflowPath] <- getArgs
  [emulatorTrace, bodyTrace, overflowTrace] <- mapM B.readFile [emulatorPath, bodyPath, overflowPath]
  scratch <- getEnv "TEST_TMPDIR"
  failures <- newIORef (0 :: Int)
  let check name ok = unless ok (putStrLn ("FAIL " ++ name) >> modifyIORef' failures (+ 1))
      symbols = parsed imageSymbols

  -- The plan.
  full <- either fail pure (planWindows LogStoreFull symbols)
  header <- either fail pure (planWindows LogStoreHeader symbols)
  let roles = map windowRole full
  check "the full plan is 644 windows and the header-only plan 115" (length full == 644 && length header == 115)
  check "every window is 1..248 bytes" (all (\w -> windowBytes w >= 1 && windowBytes w <= 248) full)
  check "the flag word comes first, then the trace header through the alias"
    (take 3 [(windowRole w, windowAddress w) | w <- full] == [(Flag, 0x0061c008), (TraceHead, 0x40bf0000), (TraceHead, 0x40bf00f8)])
  let firstOf role = length (takeWhile (/= role) roles)
  check "halt records, counters, keep-first, wrapping, then the log store, in that order"
    (firstOf (HaltRecord "rb_unit_halt_record") < firstOf (Counters 0) && firstOf (Counters 1) < firstOf (KeepFirst 0)
      && firstOf (KeepFirst 1) < firstOf (Wrapping 0) && firstOf (Wrapping 1) < firstOf StatusAgain
      && firstOf StatusAgain < firstOf LogHeader && last roles == LogSlots)
  check "the bank record is the 32 bytes below __fixed_body_start"
    ([(windowAddress w, windowBytes w) | w <- full, windowRole w == BankRecord] == [(0x00aca400, 32)])
  check "the rendered plan parses back to the same windows"
    (parsePlan (renderPlan full) == Right [(windowIndex w, windowAddress w, windowBytes w, windowPurpose w) | w <- full])
  check "the decoder matches a plan only against its own symbols"
    (fmap length (matchPlan symbols (renderPlan header)) == Right 115
      && either (const True) (const False) (matchPlan (parsed (map (\(a, s, n) -> if n == "rb_heap_halt_record" then (a + 4, s, n) else (a, s, n)) imageSymbols)) (renderPlan full)))
  let refuses rows = either (const True) (const False) (planWindows LogStoreFull (parsed rows))
  check "a trace symbol of another size is refused" (refuses [(a, if n == "XM1_TRACE" then 0x6000 else s, n) | (a, s, n) <- imageSymbols])
  check "a missing halt record is refused" (refuses (filter (\(_, _, n) -> n /= "rb_heap_halt_record") imageSymbols))
  check "a plan over 2,032 requests is refused" (refuses [(a, if n == "rb_render_frame_record" then 0x80000 else s, n) | (a, s, n) <- imageSymbols])

  -- Resolution data: one function-range row per synthetic target and one shim row.
  let ranges = C.unlines [C.intercalate "\t" ["range", "kernel0", "text", C.pack (hex8 start), "0", C.pack (show size), "00", C.pack name] | (start, size, name) <-
        [(0x0004d300, 0x200 :: Int, "kernel_task_create"), (0x0072b110, 0x40, "runtime_extend_heap_break"), (0x00f01b00, 0x100, "af_task_entry")]]
      rangesPath = scratch </> "ranges.tsv"
      root = scratch </> "root"
  B.writeFile rangesPath ranges
  createDirectoryIfMissing True (root </> "replacement" </> "fixture")
  B.writeFile (root </> "replacement" </> "fixture" </> "shims.json") (C.pack (concat
    [ "{\"unit\":\"fixture\",\"summary\":\"synthetic\",\"classification\":\"linked\",\"rows\":[{\"id\":\"fixture-01\",\"shim\":\"heap extension\""
    , ",\"kind\":\"veneer or carrier at a stock address\",\"other_side\":\"newlib\",\"owned\":\"no\",\"removal\":\"owned heap\",\"state\":\"required\""
    , ",\"evidence\":[{\"kind\":\"retained-entry\",\"requirement\":\"synthetic\",\"retained_targets\":[7516432]}]"
    , ",\"predicates\":{\"caller_closure\":\"unestablished\",\"same_image_comparison\":\"unestablished\",\"direct_owned_api\":\"unestablished\"}}]}" ]))
  resolution <- loadResolution rangesPath root Nothing
  let decodeIn name trace keep = do
        directory <- capture (scratch </> name) trace full keep
        captured <- readCapture directory 0 full
        either (\e -> error (name ++ ": " ++ e)) pure (decodeCapture resolution symbols full captured)
      kinds core d = [eventKind e | e <- decodedEvents d, eventCore e == core]
      json = decodedJson

  -- The emulator's route, whole.
  emulator <- decodeIn "emulator" emulatorTrace (const True)
  check "a whole capture misses no window" (null (decodedMissing emulator))
  check "core 0's records decode in order"
    (kinds 0 emulator == ["milestone", "retained-enter", "retained-return", "peer-post", "retained-enter", "retained-return", "kernel-post", "milestone"])
  check "core 1's records decode in order" (kinds 1 emulator == ["retained-enter", "retained-return", "milestone"])
  enter <- case [e | e <- decodedEvents emulator, eventKind e == "retained-enter"] of
    e : _ -> pure e
    [] -> fail "no retained entry decoded"
  let enterJson = toJSON enter
  check "a retained target resolves to its function range" (text (field "name" (field "function" (field "target" enterJson))) == show ("kernel_task_create" :: String))
  check "kernel entries and owned counters decode per core"
    ([(counterCore c, counterIndex c, counterValue c) | c <- decodedCounters emulator] == [(0, 5, 3), (0, 384, 10)])
  let ej = json emulator
  check "the bank record and flag decode" (field "preloaded_flag" ej == Number 1 && field "magic_ok" (field "bank_record" ej) == Bool True)
  check "the trace build id matches the bank record's" (field "build_id_matches_bank_record" (field "trace" ej) == Bool True)
  check "the clock provenance decodes" (field "source" (field "clock" (field "trace" ej)) == String "TK0W")
  check "the log store header decodes" (field "capacity" (field "log_store" ej) == Number 0x1ffc && field "nonzero_slots" (field "log_store" ej) == Number 1)

  -- The body's run, its panic and shim resolution.
  body <- decodeIn "body" bodyTrace (const True)
  let bj = json body
      heap = [toJSON e | e <- decodedEvents body, eventKind e == "retained-enter", fst (eventWords e) == 0x0072b110]
  check "a retained target resolves to its shim row" (map (field "shim_rows" . field "target") heap == [Array (V.fromList [String "fixture-01"])])
  check "the panic record decodes with its location"
    (map (field "location") (array (field "panic" (field "trace" bj))) == [String "0x0000beef"])

  -- A capture that stops early: named windows missing, what was read still decodes.
  early <- decodeIn "early" bodyTrace ((< 3) . windowIndex)
  check "a short capture names every window it lacks" (map windowIndex (decodedMissing early) == [3 .. length full - 1])
  check "the trace header of a short capture still decodes" (field "readable" (field "trace" (json early)) == Bool True && null (decodedEvents early))
  flagOnly <- decodeIn "flag-only" bodyTrace ((< 1) . windowIndex)
  check "a capture without the trace header decodes the flag and refuses the trace"
    (field "preloaded_flag" (json flagOnly) == Number 1 && field "readable" (field "trace" (json flagOnly)) == Bool False)
  noBracket <- decodeIn "no-bracket" overflowTrace ((/= StatusAgain) . windowRole)
  check "without the status re-read, wrapping records are marked unbracketed"
    (not (null [e | e <- decodedEvents noBracket, eventRing e == "wrapping"]) && all (\e -> eventRing e /= "wrapping" || not (eventTrusted e)) (decodedEvents noBracket))

  -- Past both rings: keep-first holds the first 384, wrapping the newest that the read can trust.
  overflow <- decodeIn "overflow" overflowTrace (const True)
  let wrapping = [(eventIndex e, fst (eventWords e)) | e <- decodedEvents overflow, eventRing e == "wrapping"]
  check "keep-first keeps the first 384 records" ([fst (eventWords e) | e <- decodedEvents overflow, eventRing e == "keep-first"] == [0 .. 383])
  check "the wrapping ring keeps the newest records the read can trust" (wrapping == [(i, 384 + fromIntegral i) | i <- [45 .. 299]])
  check "the gap counts the wrapping records lost" ([(gapCore g, gapKeepFull g, gapWrappingLost g) | g <- decodedGaps overflow, gapCore g == 1] == [(1, True, 45)])

  -- Compare, through the decoded JSON documents.
  let roundTrip d = either error id (eitherDecodeStrict' (L.toStrict (encode (json d)))) :: Run
      result = compareRuns (roundTrip emulator) (roundTrip body)
      strings v = [s | String s <- array v]
  check "the body used 0x72b110, kernel entry 9, a timeout and a panic that the emulator did not"
    (all (`elem` strings (field "used_only_by_body" result)) ["retained 0x0072b110", "counter kernel-entry A 9", "completion op=7", "panic"])
  check "the emulator used the kernel post the body did not" (strings (field "used_only_by_emulator" result) == ["kernel-post queue=50 op=0x0110"])
  check "the post's result differs"
    (any (\r -> field "interface" r == String "peer queue=50 op=0x0110" && field "body" r == Array (V.fromList [String "NoBlock"])) (array (field "results" result)))
  check "core 0's order differs and core 1's does not" (map (field "core") (array (field "order" result)) == [Number 0])
  check "0xf01bc8 never completed on the body only"
    ([field "status" i | i <- array (field "body" (field "never_completed" result)), field "interface" i == String "retained 0x00f01bc8"] == [String "open"]
      && null (array (field "emulator" (field "never_completed" result)))
      && all (`elem` strings (field "incomplete_only_on_body" result)) ["retained 0x00f01bc8", "completion op=7"])

  count <- readIORef failures
  when (count > 0) exitFailure
  putStrLn "trace tool tests passed"
