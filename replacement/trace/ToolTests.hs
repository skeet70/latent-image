{-# LANGUAGE OverloadedStrings #-}
-- | The read plan, decoder and compare mode against synthetic `XM1_TRACE` images that
-- `fixture.rs` wrote with the crate's own host writer, laid into synthetic `read-ram` captures.
module Main (main) where

import Control.Monad (forM, forM_, unless, when)
import Data.Aeson (Value (..), eitherDecodeStrict', encode, object, toJSON, (.=))
import qualified Data.Aeson.Key as K
import qualified Data.Aeson.KeyMap as KM
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import qualified Data.ByteString.Lazy as L
import Data.Bits (shiftR, (.&.))
import Data.Either (isLeft)
import Data.IORef
import Data.List (isInfixOf, isPrefixOf, isSuffixOf, nub, sort, sortOn)
import qualified Data.Map.Strict as M
import qualified Data.Text as T
import qualified Data.Vector as V
import Data.Word (Word32)
import qualified Emulation.Sha256 as S
import qualified FujiAF.FirstStage as F
import GHC.IO.Encoding (setLocaleEncoding, utf8)
import qualified Replacement.FixedImage.Layout as FL
import Replacement.Trace.Compare
import Replacement.Trace.Decode
import Replacement.Trace.Expect
import Replacement.Trace.Plan
import Replacement.Trace.LiveView
import System.Directory (createDirectoryIfMissing)
import System.Environment (getArgs, getEnv)
import System.Exit (ExitCode (..), exitFailure)
import System.FilePath ((</>))
import System.Process (readProcessWithExitCode)

symbolsText :: [(Word32, Word32, String)] -> B.ByteString
symbolsText rows = C.unlines [C.pack (hex address ++ " " ++ hex size ++ " D " ++ name) | (address, size, name) <- rows]
  where hex v = drop 2 (hex8 v)

imageSymbols :: [(Word32, Word32, String)]
imageSymbols =
  [ (0x00aca420, 0, "__fixed_body_start"), (0x00bdf8c0, 0x14, "rb_unit_halt_record"), (0x00bdf8d4, 0x0c, "rb_heap_halt_record")
  , (0x00bdfdd8, 0x78, "rb_render_frame_record"), (0x00be6638, 8, "XM1_SACLAC_SELECTION_HALT"), (0x00bf0000, 0x6f00, "XM1_TRACE") ]

parsed :: [(Word32, Word32, String)] -> [F.Symbol]
parsed rows = either error id (F.parseSymbols (symbolsText rows))

le32 :: Word32 -> B.ByteString
le32 v = B.pack [fromIntegral (v `shiftR` (8 * i) .&. 0xff) | i <- [0 .. 3]]

-- | The bytes a camera running this trace image would return for a window: synthetic stock state
-- around the trace (flag 1, the SD route; no lens; a boot log of the record's three stages, the
-- last ending at counter `lastEnd`).
content :: B.ByteString -> Window -> B.ByteString
content = contentWith 0x1480

contentWith :: Word32 -> B.ByteString -> Window -> B.ByteString
contentWith lastEnd trace w = B.take (windowBytes w) (B.drop offset region)
  where
    (regionBase, region) = case windowRole w of
      Flag -> (flagAddress, le32 1)
      Lens "detect-input" -> (0x00828230, B.pack [2, 0, 0, 0])
      Lens _ -> (windowAddress w, B.replicate (windowBytes w) 0)
      LensCom "state" -> (windowAddress w, B.concat (replicate (windowBytes w `div` 4) (le32 1)))
      LensCom _ -> (windowAddress w, B.replicate (windowBytes w) 0)
      LiveView _ _ -> (windowAddress w, B.replicate (windowBytes w) 0)
      BankRecord -> (0x00aca400, bankBytes)
      HaltRecord "rb_unit_halt_record" -> (0x00bdf8c0, le32 0x4c484252 <> B.replicate 16 0)
      HaltRecord _ -> (windowAddress w, B.replicate (windowBytes w) 0)
      HeapBreak -> (heapBreakAddress, le32 0x00a00000)
      BootLogControl -> (bootLogControlAddress, B.concat (map le32 [bootLogAddress, 8, 20]))
      BootLog -> (bootLogAddress, B.concat (map le32 (bootWords lastEnd)))
      DispatchTables -> (dispatchTablesAddress, dispatchRegion)
      ModalTables -> (windowAddress w, B.concat [le32 (modalWord a) | a <- [windowAddress w, windowAddress w + 4 .. windowAddress w + fromIntegral (windowBytes w) - 4]])
      LogHeader -> (logStoreAddress, C.pack "syslog Ver 2.3" <> B.replicate 14 0 <> B.pack [0xfc, 0x1f, 0x33, 0x03] <> B.replicate 20 0)
      Tick -> (tickAddress, le32 1234)
      LogSlots -> (logStoreAddress + 0x34, B.replicate 16 7 <> B.replicate (logStoreBytes - 0x34 - 16) 0)
      StrobeState -> (windowAddress w, le32 0x00010009)
      Task1StackLow -> (task1StackLowAddress, staleStack)
      AutoPowerOff _ -> (windowAddress w, B.replicate (windowBytes w) 0)
      _ -> (0x40bf0000, trace)
    offset = fromIntegral (windowAddress w - regionBase)

-- | Task 1's stack low end as a boot that does not fill it leaves it: 256 differing words.
staleStack :: B.ByteString
staleStack = B.concat [le32 (0x00a40000 + 4 * i) | i <- [0 .. 255]]

-- | `bytesFor` with the auto power-off override's cells reading `a` at 0x956b8c, `b` at 0x9500ec
-- and `byte` at 0x96b465 (byte 1 of the word 0x96b464).
withPowerOff :: Word32 -> Word32 -> Word32 -> (Window -> B.ByteString) -> Window -> B.ByteString
withPowerOff a b byte bytesFor w = case windowRole w of
  AutoPowerOff "0x956b8c" -> le32 a
  AutoPowerOff "0x9500ec" -> le32 b
  AutoPowerOff "0x96b465" -> le32 (byte * 0x100)
  _ -> bytesFor w

isPowerOff :: Role -> Bool
isPowerOff role = case role of AutoPowerOff _ -> True; _ -> False

isLiveView :: Role -> Bool
isLiveView role = case role of LiveView _ _ -> True; RootCycles _ -> True; ScanoutCommits _ _ -> True; _ -> False

isLensCom :: Role -> Bool
isLensCom role = case role of LensCom _ -> True; _ -> False

-- | `bytesFor` with the general heap's break word reading `value`.
withHeap :: Word32 -> (Window -> B.ByteString) -> Window -> B.ByteString
withHeap value bytesFor w
  | windowRole w == HeapBreak = le32 value
  | otherwise = bytesFor w

-- | `bytesFor` with task 1's stack low end read from `stack` instead.
withStack :: B.ByteString -> (Window -> B.ByteString) -> Window -> B.ByteString
withStack stack bytesFor w
  | windowRole w == Task1StackLow = B.take (windowBytes w) (B.drop (fromIntegral (windowAddress w - task1StackLowAddress)) stack)
  | otherwise = bytesFor w

-- | `stack` with words `from .. to` replaced by `value`.
stackWith :: Int -> Int -> Word32 -> B.ByteString -> B.ByteString
stackWith from to value stack = B.take (4 * from) stack <> B.concat (replicate (to - from + 1) (le32 value)) <> B.drop (4 * (to + 1)) stack

-- | One pass of a read-ram output directory for the plan `given` (journal indices are positions in
-- it), holding the windows `keep` admits, each with the bytes `bytesFor` gives. The journal times
-- every read at 99 ns, the C1 plan's second live-view read (and its Root count) 0.5 s later.
capturePass :: FilePath -> Int -> [Window] -> (Window -> B.ByteString) -> (Window -> Bool) -> IO ()
capturePass directory pass given bytesFor keep = do
  createDirectoryIfMissing True (directory </> "ram")
  lines' <- forM [(i, w) | (i, w) <- zip [0 :: Int ..] given, keep w] $ \(i, w) -> do
    let bytes = bytesFor w
        tick = case windowRole w of LiveView 1 _ -> 500000099; RootCycles 1 -> 500000099; _ -> 99 :: Integer
    B.writeFile (directory </> captureName pass (windowAddress w)) bytes
    pure (C.pack (show (1 :: Int, "camera" :: String, show tick, "ram-read" :: String,
      "pass=" ++ show pass ++ ";index=" ++ show i ++ ";address=" ++ hex8 (windowAddress w) ++ ";length=" ++ show (windowBytes w)
      ++ ";purpose=" ++ windowPurpose w ++ ";sha256=" ++ S.sha256Hex (S.sha256 bytes)) ++ "\n"))
  B.appendFile (directory </> "journal.v1") (B.concat lines')

-- | The logger's buffer: first half 0x1d40/0x1d70 then 0x1f30/0x1f48, second half 0x1e7c/0x1fbc,
-- each followed by the `DETS` marker the next entry overwrites.
bootWords :: Word32 -> [Word32]
bootWords lastEnd = take 40 (half0 ++ replicate (16 - length half0) 0 ++ half1 ++ repeat 0)
  where
    half0 = [0x1000, 0x01000200, 0x1100, 0x11000200, 0x1200, 0x01000100, 0x1300, 0x11000100, 0x53544544]
    half1 = [0x1400, 0x01000000, lastEnd, 0x11000000, 0x53544544]

-- | Synthetic saclac tables: action tables back to back from 0xf10808 (entry e holds 0xf01c48 +
-- 0x10e), second tables from 0xf11800 (machine m's at + 8m, words 0xf20000 + 8m + 4j), and the
-- two base arrays naming them.
dispatchRegion :: B.ByteString
dispatchRegion = B.concat [le32 (at a) | a <- [dispatchTablesAddress, dispatchTablesAddress + 4 .. dispatchTablesAddress + fromIntegral dispatchTablesBytes - 4]]
  where
    actions = fromIntegral (sum saclacActionCounts) :: Word32
    starts = scanl (+) 0 (map fromIntegral saclacActionCounts) :: [Word32]
    at a
      | a >= actionTableBases && a < actionTableBases + 148 = 0xf10808 + 4 * (starts !! fromIntegral ((a - actionTableBases) `div` 4))
      | a >= secondTableBases && a < secondTableBases + 148 = 0xf11800 + 8 * ((a - secondTableBases) `div` 4)
      | a >= 0xf10808 && a < 0xf10808 + 4 * actions = 0x00f01c48 + 0x10 * ((a - 0xf10808) `div` 4)
      | a >= 0xf11800 && a < 0xf11800 + 8 * 37 = 0x00f20000 + (a - 0xf11800)
      | otherwise = 0

bankBytes :: B.ByteString
bankBytes = B.concat (map le32 [FL.recordMagic, 0x00aca400, 0x0011b6a8, 0xdeadbeef, 0x5ca1ab1e, 0x00be5aa8, 0x00bf1640, 0])

-- | A booted SD RAM image as the decoder takes it (offset = RAM address): the bank record, the saclac
-- tables with the word at 0xf10820 changed, and the modal pointers and tables.
bootedImage :: B.ByteString
bootedImage = B.concat (place 0 (sortOn fst pieces))
  where
    pieces =
      [ (0x00aca400, bankBytes)
      , (dispatchTablesAddress, B.take 24 dispatchRegion <> le32 0xdeadbeef <> B.drop 28 dispatchRegion)
      , (modalActionPointers, B.concat (map (le32 . fst) modalActionTables)) ]
      ++ [ (base, B.concat [le32 (modalWord a) | a <- [base, base + 4 .. base + 4 * fromIntegral n - 4]]) | (base, n) <- modalActionTables ]
    place at ((address, bytes) : rest) = B.replicate (fromIntegral address - at) 0 : bytes : place (fromIntegral address + B.length bytes) rest
    place _ [] = []

-- | Synthetic modal tables: the pointer array names the real bases, every table word is
-- 0xe00000 + (address - 0xcd0000).
modalWord :: Word32 -> Word32
modalWord a
  | a >= modalActionPointers && a < modalActionPointers + 4 * 174 = fst (modalActionTables !! fromIntegral ((a - modalActionPointers) `div` 4))
  | otherwise = 0x00e00000 + (a - 0x00cd0000)

-- | A trace image with the word at `at` replaced.
setWord :: Int -> Word32 -> B.ByteString -> B.ByteString
setWord at value trace = B.take at trace <> le32 value <> B.drop (at + 4) trace

wordAt :: Int -> B.ByteString -> Word32
wordAt at bytes = sum [fromIntegral (B.index bytes (at + i)) * 256 ^ i | i <- [0 .. 3]]

-- | A trace image whose core-0 committed count is one lower, as a header read taken while the last
-- keep-first write was still in flight.
behind :: B.ByteString -> B.ByteString
behind trace = setWord 0x84 (wordAt 0x84 trace - 1) trace

field :: String -> Value -> Value
field name (Object o) = maybe Null id (KM.lookup (K.fromString name) o)
field _ _ = Null

array :: Value -> [Value]
array (Array a) = V.toList a
array _ = []

main :: IO ()
main = do
  setLocaleEncoding utf8
  [emulatorPath, bodyPath, overflowPath, binary] <- getArgs
  [emulatorTrace, bodyTrace, overflowTrace] <- mapM B.readFile [emulatorPath, bodyPath, overflowPath]
  scratch <- getEnv "TEST_TMPDIR"
  failures <- newIORef (0 :: Int)
  let check name ok = unless ok (putStrLn ("FAIL " ++ name) >> modifyIORef' failures (+ 1))
      symbols = parsed imageSymbols

  -- The plan.
  full <- either fail pure (planWindows PlanFull symbols)
  header <- either fail pure (planWindows PlanMinimal symbols)
  let roles = map windowRole full
      firstOf role = length (takeWhile (/= role) roles)
  check "the full plan is 946 windows and the minimal plan 178" (length full == 946 && length header == 178)
  check "the plan reads stock's strobe charger state at every stop, as the minimal plan's last window, in every plan and resume plan"
    ([(windowAddress w, windowBytes w) | w <- header, windowRole w == StrobeState] == [(0x0096b56c, 4)]
      && [windowRole w | w <- drop (length header - 1) header] == [StrobeState]
      && either (const False) (any ((== StrobeState) . windowRole)) (resumePlan (length full - 1) full))
  check "every window lies in read-ram's DRAM grant, [0, 0x20000000) or [0x40000000, 0x60000000)"
    (all (\w -> let end = toInteger (windowAddress w) + toInteger (windowBytes w) in end <= 0x20000000 || (windowAddress w >= 0x40000000 && end <= 0x60000000)) full)
  check "each core's display-interrupt counter (index 389) is read next to each live-view read, the second read a word earlier"
    ([(windowRole w, windowAddress w, windowBytes w) | w <- full, case windowRole w of ScanoutCommits _ _ -> True; _ -> False]
      == [ (ScanoutCommits 0 0, 0x40bf2f54, 4), (ScanoutCommits 0 1, 0x40bf5f54, 4), (ScanoutCommits 1 0, 0x40bf2f50, 8), (ScanoutCommits 1 1, 0x40bf5f50, 8) ]
      && [windowRole w | w <- take 3 (dropWhile ((/= RootCycles 0) . windowRole) full)] == [RootCycles 0, ScanoutCommits 0 0, ScanoutCommits 0 1])
  check "the minimal plan reads no stock table and no log slot"
    (not (any ((`elem` [DispatchTables, ModalTables, LogSlots]) . windowRole) header))
  check "every window is 1..248 bytes" (all (\w -> windowBytes w >= 1 && windowBytes w <= 248) full)
  check "the flag word comes first, then the trace header, the refusal area and the exception records through the alias, task 1's stack low end, the halt records"
    (take 20 [(windowRole w, windowAddress w) | w <- full] ==
      [(Flag, 0x0061c008), (TraceHead, 0x40bf0000), (TraceHead, 0x40bf00f8)]
      ++ [(Refusals, a) | a <- [0x40bf68f0, 0x40bf69e8 .. 0x40bf6ec0]]
      ++ [(Exceptions, 0x40bf6830)]
      ++ [(Task1StackLow, a) | a <- [0x00a4b200, 0x00a4b2f8 .. 0x00a4b5e0]]
      ++ [ (HaltRecord "rb_unit_halt_record", 0x00bdf8c0), (HaltRecord "rb_heap_halt_record", 0x00bdf8d4)
         , (HaltRecord "XM1_SACLAC_SELECTION_HALT", 0x00be6638), (HaltRecord "rb_render_frame_record", 0x00bdfdd8) ]
      && sum [windowBytes w | w <- full, windowRole w == Refusals] == 0x610
      && sum [windowBytes w | w <- full, windowRole w == Task1StackLow] == 0x400
      && [windowBytes w | w <- full, windowRole w == Exceptions] == [0xc0]
      && take 16 header == take 16 full)
  check "halt records, counters, census, keep-first, wrapping, then the dispatch tables and the log store, in that order"
    (firstOf (HaltRecord "rb_unit_halt_record") < firstOf (Counters 0) && firstOf (Counters 1) < firstOf Census && firstOf Census < firstOf (KeepFirst 0)
      && firstOf (KeepFirst 1) < firstOf (Wrapping 0) && firstOf (Wrapping 1) < firstOf StatusAgain
      && firstOf StatusAgain < firstOf BootLogControl && firstOf BootLog < firstOf DispatchTables && firstOf DispatchTables < firstOf ModalTables
      && firstOf ModalTables < firstOf LogHeader
      && last roles == LogSlots)
  check "the census is 8 windows through the alias, the saclac tables 65 from 0xf10808, the modal tables 174 in 115 runs"
    ([windowAddress w | w <- full, windowRole w == Census] == [0x40bf6140, 0x40bf6238 .. 0x40bf6808]
      && sum [windowBytes w | w <- full, windowRole w == Census] == 2 * 222 * 4
      && [windowAddress w | w <- full, windowRole w == DispatchTables] == [0x00f10808, 0x00f10900 .. 0x00f14608]
      && sum [windowBytes w | w <- full, windowRole w == DispatchTables] == 0x3e60
      && length [() | w <- full, windowRole w == ModalTables] == 174
      && sum [windowBytes w | w <- full, windowRole w == ModalTables] == 4 * (174 + sum (map snd modalActionTables)))
  check "the bank record is the 32 bytes below __fixed_body_start"
    ([(windowAddress w, windowBytes w) | w <- full, windowRole w == BankRecord] == [(0x00aca400, 32)])
  check "the rendered plan parses back to the same windows"
    (parsePlan (renderPlan full) == Right [(windowIndex w, windowAddress w, windowBytes w, windowPurpose w) | w <- full])
  check "the decoder matches a plan only against its own symbols"
    (fmap (length . matchGiven) (matchPlan symbols (renderPlan header)) == Right 178
      && isLeft (matchPlan (parsed [(if n == "rb_heap_halt_record" then a + 4 else a, s, n) | (a, s, n) <- imageSymbols]) (renderPlan full)))
  -- An older plan: the minimal plan without the window added since (the strobe state), renumbered
  -- as an earlier tool wrote it.
  let olderPlan = zipWith (\i w -> w { windowIndex = i }) [0 ..] [w | w <- header, windowRole w /= StrobeState]
  check "an older plan whose windows are all the generated plan's, in order, matches the smallest such plan with the others left out"
    (fmap (\m -> (length (matchFull m), map windowIndex (matchGiven m), matchResumeFrom m)) (matchPlan symbols (renderPlan olderPlan))
        == Right (178, [windowIndex w | w <- header, windowRole w /= StrobeState], Nothing)
      && isLeft (matchPlan symbols (renderPlan (reverse (take 2 olderPlan)))))
  let refuses rows = isLeft (planWindows PlanFull (parsed rows))
  check "a trace symbol of another size is refused" (refuses [(a, if n == "XM1_TRACE" then 0x6000 else s, n) | (a, s, n) <- imageSymbols])
  check "a missing halt record is refused" (refuses (filter (\(_, _, n) -> n /= "rb_heap_halt_record") imageSymbols))
  check "a plan over 2,032 requests is refused" (refuses [(a, if n == "rb_render_frame_record" then 0x80000 else s, n) | (a, s, n) <- imageSymbols])
  resume <- either fail pure (resumePlan 60 full)
  let identity = [windowIndex w | w <- resume, windowIndex w < 60]
  check "a resume plan re-reads the trace header, the refusal area, the exception records, task 1's stack low end, the unit halt record, lens communication, the live-view windows, both cores' first keep-first windows and the boot log, then window 60 on"
    (identity == filter (< 60) ([1 .. 15] ++ [firstOf (HaltRecord "rb_unit_halt_record")] ++ [windowIndex w | w <- full, isLensCom (windowRole w)]
                                ++ [windowIndex w | w <- full, isLiveView (windowRole w)] ++ [firstOf HeapBreak]
                                ++ [windowIndex w | w <- full, isPowerOff (windowRole w)] ++ [firstOf (KeepFirst 0), firstOf (KeepFirst 1), firstOf BootLog])
      && length [() | w <- resume, isLiveView (windowRole w)] == 2 * length liveViewWindows + 2 + 4
      && [windowIndex w | w <- resume, windowIndex w >= 60] == [60 .. length full - 1])
  check "the decoder recognises a resume plan and where it starts"
    (fmap matchResumeFrom (matchPlan symbols (renderPlan resume)) == Right (Just 60))
  check "a resume plan outside the plan is refused" (isLeft (resumePlan (length full) full))

  -- Resolution data: one function-range row per synthetic target and one shim row.
  let ranges = C.unlines [C.intercalate "\t" ["range", "kernel0", "text", C.pack (hex8 start), "0", C.pack (show size), "00", C.pack name] | (start, size, name) <-
        [(0x0004d300, 0x200 :: Int, "kernel_task_create"), (0x0072b110, 0x40, "runtime_extend_heap_break"), (0x00f01b00, 0x100, "af_task_entry"), (0x00f01c98, 0x10, "saclac_m0_action_5")]]
      rangesPath = scratch </> "ranges.tsv"
      root = scratch </> "root"
  B.writeFile rangesPath ranges
  createDirectoryIfMissing True (root </> "replacement" </> "fixture")
  B.writeFile (root </> "replacement" </> "fixture" </> "shims.json") (C.pack (concat
    [ "{\"unit\":\"fixture\",\"summary\":\"synthetic\",\"classification\":\"linked\",\"rows\":[{\"id\":\"fixture-01\",\"shim\":\"heap extension\""
    , ",\"kind\":\"veneer or carrier at a stock address\",\"other_side\":\"newlib\",\"owned\":\"no\",\"removal\":\"owned heap\",\"state\":\"required\""
    , ",\"evidence\":[{\"kind\":\"retained-entry\",\"requirement\":\"synthetic\",\"retained_targets\":[7516432]}]"
    , ",\"predicates\":{\"caller_closure\":\"unestablished\",\"same_image_comparison\":\"unestablished\",\"direct_owned_api\":\"unestablished\"}}]}" ]))
  let sitesPath = scratch </> "c1-sites.json"
  B.writeFile sitesPath (C.pack (concat
    [ "{\"sites\":[{\"site\":\"0x0101\",\"name\":\"task create\"}]"
    , ",\"counters\":[{\"counter\":5,\"name\":\"kernel_task_create\",\"target\":\"0x0004d39c\"}"
    , ",{\"counter\":6,\"name\":\"heap halt\",\"target\":\"rb_heap_halt_record\"}"
    , ",{\"counter\":416,\"name\":\"guard 0x0385 refusals\",\"budget_site\":\"0x0385\"}"
    , ",{\"counter\":436,\"name\":\"lens link refusals\",\"budget_site\":\"0x0398\"}]}" ]))
  resolution <- loadResolution symbols rangesPath root (Just sitesPath)
  check "a counter target named by an owned symbol resolves through the image's symbols"
    (M.lookup 6 (resolutionCounters resolution) == Just ("heap halt", Just 0x00bdf8d4))
  let source name given passes = do
        let directory = scratch </> name
        mapM_ (\(pass, bytesFor, keep) -> capturePass directory pass given bytesFor keep) passes
        match <- either fail pure (matchPlan symbols (renderPlan given))
        readSource directory match
      decodeWith sources = decodeSources resolution symbols Nothing full 0 sources
      decodeBytes name bytesFor keep = do
        s <- source name full [(0, bytesFor, keep)]
        either (\e -> fail (name ++ ": " ++ e)) pure (decodeWith [s])
      decodeIn name trace = decodeBytes name (content trace)
      kinds core d = [eventKind e | e <- decodedEvents d, eventCore e == core]
      json = decodedJson

  -- The emulator's route, whole.
  emulator <- decodeIn "emulator" emulatorTrace (const True)
  check "a whole capture misses no window" (null (decodedMissing emulator))
  check "core 0's records decode in order, the initialisation record first"
    (kinds 0 emulator == ["milestone", "milestone", "retained-enter", "retained-return", "peer-post", "retained-enter", "retained-return", "kernel-post", "milestone"])
  check "core 1's records decode in order" (kinds 1 emulator == ["milestone", "retained-enter", "retained-return", "milestone"])
  check "each core's ring opens with its initialisation record"
    (and [ take 1 [(eventInterface e, eventWords e) | e <- decodedEvents emulator, eventCore e == core] == [("milestone trace-init", (0, fromIntegral core))] | core <- [0, 1 :: Int] ])
  enter <- case [e | e <- decodedEvents emulator, eventKind e == "retained-enter"] of
    e : _ -> pure e
    [] -> fail "no retained entry decoded"
  check "a retained target resolves to its function range" (field "name" (field "function" (field "target" (toJSON enter))) == String "kernel_task_create")
  check "direct-call and owned counters decode per core, named from the site table or by range"
    ([(counterCore c, counterIndex c, counterLabel c, counterTarget c, counterValue c) | c <- decodedCounters emulator] ==
      [(0, 5, "kernel_task_create", Just "0x0004d39c", 3), (0, 384, "owned 0", Nothing, 10)])
  let ej = json emulator
  check "the bank record and flag decode" (field "preloaded_flag" ej == Number 1 && field "magic_ok" (field "bank_record" ej) == Bool True)
  check "the trace build id matches the bank record's" (field "build_id_matches_bank_record" (field "trace" ej) == Bool True)
  check "the clock provenance decodes" (field "source" (field "clock" (field "trace" ej)) == String "TK0W")
  check "the lens state decodes" (field "detect_debounced" (field "lens" ej) == Number 0 && field "bf54" (field "lens" ej) == Number 0)
  check "the boot log is labelled by route" (field "route" (field "boot_log" ej) == String "sd" && field "writer" (field "boot_log" ej) /= Null)
  check "the log store header decodes" (field "capacity" (field "log_store" ej) == Number 0x1ffc && field "nonzero_slots" (field "log_store" ej) == Number 1)
  let rows name keys d = [map (`field` r) keys | r <- array (field name (field "boot_log" (json d)))]
  check "the boot record's stamps decode with their call sites, both halves"
    (rows "stamps" ["half", "site", "counter"] emulator ==
      [ [Number 0, String "0x1d40", Number 0x1000], [Number 0, String "0x1d70", Number 0x1100], [Number 0, String "0x1f30", Number 0x1200]
      , [Number 0, String "0x1f48", Number 0x1300], [Number 1, String "0x1e7c", Number 0x1400], [Number 1, String "0x1fbc", Number 0x1480] ])
  let censusRows d = [map (`field` r) ["core", "entry", "set", "table", "index", "entry_address", "word", "function"] | r <- array (field "census" (json d))]
  check "the census lists the entries the dispatchers entered, resolved through the tables read from RAM"
    (censusRows emulator ==
      [ [Number 0, Number 5, String "saclac-action", Number 0, Number 5, String "0x00f1081c", String "0x00f01c98", String "saclac_m0_action_5"]
      , [Number 0, Number 100, String "saclac-action", Number 3, Number 15, String "0x00f10998", String "0x00f02288", Null]
      , [Number 0, Number 964, String "modal-action", Number 0, Number 3, String "0x00cd7318", String "0x00e07318", Null] ])
  check "no normal-operation call was rejected" (field "rejected" (field "trace" ej) == toJSON [0, 0 :: Int])
  fullImaged <- source "emulator-imaged" full [(0, content emulatorTrace, const True)]
  minimalImaged <- source "emulator-minimal" header [(0, content emulatorTrace, const True)]
  case (decodeSources resolution symbols (Just bootedImage) full 0 [fullImaged], decodeSources resolution symbols (Just bootedImage) header 0 [minimalImaged]) of
    (Right withImage, Right minimal) -> do
      let ij = field "image" (json withImage)
      check "with the booted image, a full and a minimal capture resolve the census alike"
        (censusRows withImage == censusRows emulator && censusRows minimal == censusRows emulator)
      check "the image check confirms the bank record and names the one table word that differs at runtime"
        (field "bank_record_matches" ij == Bool True && field "table_words_checked" ij == Number 10309
          && [[field "address" r, field "image" r, field "captured" r] | r <- array (field "table_differences" ij)]
               == [[String "0x00f10820", String "0xdeadbeef", String "0x00f01ca8"]])
      check "a minimal capture checks no table word" (field "table_words_checked" (field "image" (json minimal)) == Number 0)
    (a, b) -> check ("decode with the booted image: " ++ either id (const "") a ++ either id (const "") b) False
  check "each stage runs from its 0x01 code to its 0x11 code"
    (rows "stages" ["half", "stage", "counts"] emulator ==
      [[Number 0, String "0x00000200", Number 0x100], [Number 0, String "0x00000100", Number 0x100], [Number 1, String "0x00000000", Number 0x80]])
  check "consecutive stamps give the steps of each half" (length (rows "steps" ["counts"] emulator) == 4)
  check "no unmasked call is reported when none happened"
    (field "unmasked_calls" (field "trace" ej) == toJSON [0, 0 :: Int] && field "unmasked_note" (field "trace" ej) == Null)
  unmaskedDecode <- decodeIn "unmasked" (setWord 0xe0 3 emulatorTrace) (const True)
  check "core 1's unmasked calls are reported with the race they allow"
    (field "unmasked_calls" (field "trace" (json unmaskedDecode)) == toJSON [0, 3 :: Int] && field "unmasked_note" (field "trace" (json unmaskedDecode)) /= Null)
  rejectedDecode <- decodeIn "rejected" (setWord 0xe4 2 emulatorTrace) (const True)
  check "core 1's rejected normal-operation calls are reported with a note"
    (field "rejected" (field "trace" (json rejectedDecode)) == toJSON [0, 2 :: Int] && field "rejected_note" (field "trace" (json rejectedDecode)) /= Null
      && field "rejected_note" (field "trace" ej) == Null)

  -- The body's run, its panic and shim resolution.
  body <- decodeBytes "body" (contentWith 0x1500 bodyTrace) (const True)
  let bj = json body
      heap = [toJSON e | e <- decodedEvents body, eventKind e == "retained-enter", fst (eventWords e) == 0x0072b110]
  check "a retained target resolves to its shim row" (map (field "shim_rows" . field "target") heap == [Array (V.fromList [String "fixture-01"])])
  check "the panic record decodes with its location as the cause, in each stop and merged"
    ([field "location" (field "cause" p) | c <- array (field "stops" bj), p <- array (field "panic" c)] == [String "0x0000beef"]
      && [map (`field` p) ["core", "count", "later_panics", "ring_records"] | p <- array (field "cores" (field "panics" bj))] == [map Number [0, 1, 0, 0]]
      && String "PANIC on core 0: first at pc 0x00acc000 (the cause), 0 later panic(s)" `elem` array (field "alerts" bj))
  laterPanics <- decodeBytes "later-panics" (contentWith 0x1500 (setWord 0x104 3 bodyTrace)) (const True)
  check "later panics are the count beside the first, which stays the cause"
    ([map (`field` p) ["count", "later_panics"] | p <- array (field "cores" (field "panics" (json laterPanics)))] == [map Number [3, 2]]
      && [field "address" (field "pc" (field "cause" p)) | p <- array (field "cores" (field "panics" (json laterPanics)))] == [String "0x00acc000"]
      && String "PANIC on core 0: first at pc 0x00acc000 (the cause), 2 later panic(s)" `elem` array (field "alerts" (json laterPanics)))
  check "a 20-byte unit halt record without a halt decodes as not halted, and no terminal word is read"
    (map (`field` field "unit_halt" bj) ["magic_ok", "halted", "cause", "later_halts"] == [Bool True, Bool False, Null, Null]
      && field "terminal" bj == Null)
  -- HaltPark's keep-first unit halt record (24 B: the first halt, then the count of later ones),
  -- the terminal word (a byte lane per core) and the terminal mark (a task record pointer per core),
  -- in an image that defines them.
  let haltedSymbols = parsed ([(a, if n == "rb_unit_halt_record" then 0x18 else s, n) | (a, s, n) <- imageSymbols]
                              ++ [(0x00be0000, 4, "rb_unit_terminal"), (0x00be0004, 8, "rb_unit_terminal_mark")])
      haltBytes = B.concat (map le32 [0x4c484252, 3, 7, 0x55, 0x0004d39c, 2])
      withHalt w
        | windowRole w == HaltRecord "rb_unit_halt_record" = B.take (windowBytes w) haltBytes
        | windowRole w == HaltRecord "rb_unit_terminal" = le32 0x00000100
        | windowRole w == HaltRecord "rb_unit_terminal_mark" = le32 0 <> le32 0x400f086c
        | otherwise = contentWith 0x1500 bodyTrace w
  haltedFull <- either fail pure (planWindows PlanFull haltedSymbols)
  haltedMinimal <- either fail pure (planWindows PlanMinimal haltedSymbols)
  check "the minimal plan reads the terminal word and mark, when the image has them, ahead of the halt records"
    (length haltedMinimal == 180
      && [(windowRole w, windowAddress w, windowBytes w) | w <- take 3 (drop 16 haltedMinimal)]
           == [(HaltRecord "rb_unit_terminal", 0x00be0000, 4), (HaltRecord "rb_unit_terminal_mark", 0x00be0004, 8), (HaltRecord "rb_unit_halt_record", 0x00bdf8c0, 0x18)])
  capturePass (scratch </> "unit-halt") 0 haltedFull withHalt (const True)
  haltedSource <- either fail pure (matchPlan haltedSymbols (renderPlan haltedFull)) >>= readSource (scratch </> "unit-halt")
  case decodeSources resolution haltedSymbols Nothing haltedFull 0 [haltedSource] of
    Left e -> check ("a keep-first unit halt record decodes: " ++ e) False
    Right d -> do
      let hj = json d
          halt = field "unit_halt" hj
      check "the unit halt record's first halt is the cause and its count what followed"
        (map (`field` halt) ["magic_ok", "halted", "later_halts"] == [Bool True, Bool True, Number 2]
          && map (`field` field "cause" halt) ["entry", "entry_name", "class", "class_name", "argument"] == [Number 3, String "Tree", Number 7, String "PresenterNode", String "0x00000055"]
          && field "name" (field "function" (field "caller_lr" (field "cause" halt))) == String "kernel_task_create"
          && String "UNIT HALT: entry 3 (Tree) class 7 (PresenterNode) (the cause), 2 later halt(s)" `elem` array (field "alerts" hj))
      check "the terminal word's byte lanes name the cores that ended, and the mark the last task record per core"
        (map (`field` field "terminal" hj) ["word", "terminal_cores"] == [String "0x00000100", toJSON [1 :: Int]]
          && [map (`field` c) ["core", "terminal", "lane", "mark_task_record"] | c <- array (field "cores" (field "terminal" hj))]
               == [[Number 0, Bool False, Number 0, String "0x00000000"], [Number 1, Bool True, Number 1, String "0x400f086c"]])
      check "the halt still names its class and task when a panic and exception require an immediate stop"
        (take 1 (array (field "alerts" hj)) == [String "C1 HALTED at stop 0: unit halt class 7 (PresenterNode), task 45, core 1, pc 0x0004d39c"]
          && take 1 (decodedTerminal d) == ["C1 HALTED at stop 0: unit halt class 7 (PresenterNode), task 45, core 1, pc 0x0004d39c"]
          && decodedDecision d == StopNow
          && map toJSON (decodedTerminal d) == take (length (decodedTerminal d)) (array (field "alerts" hj)))
  -- The Q-halt run's read (TerminalEvents 20261210T063605Z-te-c1-halt-q, read at t2): RBHL entry 9
  -- (HeapBreak), class 10 (HeapCeiling), argument the increment 0x1000, from 0x00ac73a0; core 0's
  -- lane, core 0's mark task 73's record
  -- 0x40060ecc. Stop 0 reads before the halt, stop 1 after it.
  let rbhl ws = B.concat (map le32 (0x4c484252 : ws))
      qHalt halted w
        | windowRole w == HaltRecord "rb_unit_halt_record" = rbhl (if halted then [9, 10, 0x1000, 0x00ac73a0, 0] else [0, 0, 0, 0, 0])
        | windowRole w == HaltRecord "rb_unit_terminal" = le32 (if halted then 1 else 0)
        | windowRole w == HaltRecord "rb_unit_terminal_mark" = le32 (if halted then 0x40060ecc else 0) <> le32 0
        | otherwise = content emulatorTrace w
      decodeStops name stopSymbols plan stops = do
        sources <- forM (zip [0 :: Int ..] stops) $ \(k, bytesFor) -> do
          let directory = scratch </> (name ++ "-" ++ show k)
          capturePass directory 0 plan bytesFor (const True)
          either fail pure (matchPlan stopSymbols (renderPlan plan)) >>= readSource directory
        either (\e -> fail (name ++ ": " ++ e)) pure (decodeSources resolution stopSymbols Nothing plan 0 sources)
  qHaltRun <- decodeStops "q-halt" haltedSymbols haltedFull [qHalt False, qHalt True]
  check "a halt first read at stop 1 names the task and ends the session"
    (decodedTerminal qHaltRun == ["C1 HALTED at stop 1: unit halt class 10 (HeapCeiling), task 73, core 0, pc 0x00ac73a0"]
      && decodedDecision qHaltRun == EndSession
      && take 1 (array (field "alerts" (json qHaltRun))) == map toJSON (decodedTerminal qHaltRun)
      && [map (`field` s) ["stop", "halted", "panicked"] | s <- array (field "stops" (field "terminal_events" (json qHaltRun)))]
           == [[Number 0, Bool False, Bool False], [Number 1, Bool True, Bool False]]
      && map (`field` field "halted" (field "terminal_events" (json qHaltRun))) ["entry", "entry_name", "class_name", "argument", "task"]
           == [Number 9, String "HeapBreak", String "HeapCeiling", String "0x00001000", Number 73])
  check "a read with no halt, panic or exception has no terminal lines"
    (null (decodedTerminal emulator) && field "operator" (field "terminal_events" ej) == Null)
  -- Stock's live-view pool (DisplayPlane's emulator reads): HOLD is 5, 2, 1, 1b, 1b, 1b, 1b with
  -- record 0's buffer 0x43386000 displayed and shadow 0x03386000; ROTATE is 3, 5, 2, 1 over
  -- records 0-3 and 0xd (rotate-supplied) after, record 1's buffer 0x4342ec00 displayed.
  let buffers = [0x43386000, 0x4342ec00, 0x434d7800, 0x43580400, 0x43629000, 0x576728a0, 0x5771b4a0]
      poolOf states = B.concat [B.concat (map le32 [b, s, 0x2d0, 0x1e0, 0, 0]) | (b, s) <- zip buffers states]
      hold = (poolOf [5, 2, 1, 0x1b, 0x1b, 0x1b, 0x1b], 0x03386000)
      rotate = (poolOf [3, 5, 2, 1, 0xd, 0xd, 0xd], 0x0342ec00)
      withLive (pool0, shadow0, reserve0, root0, commits0) (pool1, shadow1, reserve1, root1, commits1) w = case windowRole w of
        LiveView sample "pool" -> if sample == 0 then pool0 else pool1
        LiveView sample "shadow" -> le32 (if sample == 0 then shadow0 else shadow1)
        LiveView sample "reserve" -> let (refills, completions) = if sample == 0 then reserve0 else reserve1 in le32 refills <> le32 completions
        LiveView _ _ -> B.replicate (windowBytes w) 0
        RootCycles sample -> B.replicate (windowBytes w - 4) 0 <> le32 (if sample == 0 then root0 else root1)
        ScanoutCommits sample core -> B.replicate (windowBytes w - 4) 0 <> le32 ((if sample == 0 then commits0 else commits1) !! core)
        _ -> content emulatorTrace w
      sampleOf (pool, shadowWord) = liveSample Nothing (\name -> case name of "pool" -> Just pool; "shadow" -> Just (le32 shadowWord); _ -> Nothing)
      counted tick (refills, completions) = liveSample tick (\name -> if name == "reserve" then Just (le32 refills <> le32 completions) else Nothing)
      bounded = "bounded (within the pool's 7 records or not rising): completions keep up"
      growing = "growing (past the pool's 7 records and rising): completions fall behind the refills (emulator behaviour)"
      with5 (pool, shadowWord) reserve cycles commits = (pool, shadowWord, reserve, cycles, commits)
      cycled cycles reserve = (counted Nothing reserve) { sampleRootCycles = Just cycles }
      committed commits reserve = (counted Nothing reserve) { sampleCommits = Just commits }
      atSixty = "matches upstream's X-M1 body period of 200,000 ticks (60 fps), not the FujiMod pin's 400,000-tick period (30 fps)"
      neither = "matches neither the FujiMod pin's 400,000-tick period (30 fps) nor upstream's X-M1 body period of 200,000 ticks (60 fps)"
  check "display interrupts per input frame: the change in the owned commit count over the change in refills, across wrapping counters"
    (commitsPerFrameText (committed 60 (100, 0)) (committed 120 (130, 0)) == Just "display interrupts per input frame: 2.00 (60 commits over 30 refills)"
      && commitsPerFrameText (committed 0xfffffffe (0xfffffff0, 0)) (committed 0x1c (0x0e, 0)) == Just "display interrupts per input frame: 1.00 (30 commits over 30 refills)"
      && commitsPerFrameText (committed 7 (1, 0)) (committed 9 (1, 0)) == Just "display interrupts per input frame: no input frame refilled (2 commits over 0 refills)"
      && commitsPerFrameText (committed 0 (1, 0)) (committed 0 (31, 0)) == Just "display interrupts per input frame: none counted (0 commits over 30 refills)"
      && commitsPerFrameText (counted Nothing (1, 0)) (committed 9 (2, 0)) == Nothing)
  check "the live-view frame rate is the refills' advance over the journal's time between reads, with its 12 MHz frame period and the model it matches"
    (frameRateText (counted (Just 0) (100, 0)) (counted (Just 1000000000) (130, 0))
        == Just "live-view frame rate: 30.00 fps (\916refills 30 over 1.00 s; implies a frame period of 400000 board ticks at 12 MHz): matches the FujiMod pin's 400,000-tick period (30 fps), not upstream's X-M1 body period of 200,000 ticks (60 fps)"
      && frameRateText (counted (Just 0) (0xfffffff0, 0)) (counted (Just 500000000) (0x0e, 0))
        == Just ("live-view frame rate: 60.00 fps (\916refills 30 over 0.50 s; implies a frame period of 200000 board ticks at 12 MHz): " ++ atSixty)
      && frameRateText (counted (Just 0) (7, 0)) (counted (Just 1000000000) (7, 0))
        == Just ("live-view frame rate: 0.00 fps (\916refills 0 over 1.00 s; no frame refilled, so no frame period): " ++ neither)
      && frameRateText (counted (Just 0) (0, 0)) (counted (Just 1000000000) (45, 0))
        == Just ("live-view frame rate: 45.00 fps (\916refills 45 over 1.00 s; implies a frame period of 266667 board ticks at 12 MHz): " ++ neither)
      && frameRateText (counted Nothing (1, 0)) (counted (Just 9) (2, 0)) == Nothing
      && frameRateText (counted (Just 9) (1, 0)) (counted (Just 9) (2, 0)) == Nothing)
  check "Root cycles per output frame: the change in Root's cycle count over the change in output completions, across wrapping counters"
    (cyclesPerFrameText (cycled 1000 (100, 98)) (cycled 1030 (130, 128)) == Just "Root cycles per output frame: 1.00 (30 cycles over 30 completions)"
      && cyclesPerFrameText (cycled 0xfffffff0 (0, 0xffffffff)) (cycled 0x10 (0, 0x1f)) == Just "Root cycles per output frame: 1.00 (32 cycles over 32 completions)"
      && cyclesPerFrameText (cycled 1030 (130, 128)) (cycled 1103 (200, 198)) == Just "Root cycles per output frame: 1.04 (73 cycles over 70 completions)"
      && cyclesPerFrameText (cycled 5 (1, 1)) (cycled 9 (1, 1)) == Just "Root cycles per output frame: no output frame completed (4 cycles over 0 completions)"
      && cyclesPerFrameText (counted Nothing (1, 1)) (cycled 9 (2, 2)) == Nothing)
  check "the completion lag is refills less completions, bounded while within the pool's records or not rising, growing once past them and rising"
    (lagText Nothing (counted Nothing (100, 98)) == "completion lag 2"
      && lagText (Just (counted (Just 0) (100, 98))) (counted (Just 500000000) (101, 99)) == "completion lag 2 (was 2, change +0 over 0.50 s): " ++ bounded
      && lagText (Just (counted (Just 0) (5, 3))) (counted (Just 1000000000) (9, 5)) == "completion lag 4 (was 2, change +2 over 1.00 s): " ++ bounded
      && lagText (Just (counted (Just 0) (100, 90))) (counted (Just 1250000000) (140, 120)) == "completion lag 20 (was 10, change +10 over 1.25 s): " ++ growing
      && lagText (Just (counted Nothing (140, 120))) (counted Nothing (141, 131)) == "completion lag 10 (was 20, change -10 over ? s): " ++ bounded
      && lagText Nothing (sampleOf hold) == "completion lag not read")
  check "the pool's states read as HOLD with the displayed record, ROTATE when no record is free or unused"
    (fmap poolState (samplePool (sampleOf hold)) == Just (Hold 0) && fmap poolState (samplePool (sampleOf rotate)) == Just Rotate
      && sampleText (sampleOf hold) == "pool in HOLD (record 0 displayed, free/unused record present), displayed buffer 0x43386000, states 5 2 1 1b 1b 1b 1b"
      && sampleText (sampleOf rotate) == "pool in ROTATE (no free record: output stalled), displayed buffer 0x4342ec00, states 3 5 2 1 d d d")
  liveRun <- decodeStops "live-view" symbols full
    [ withLive (with5 hold (100, 98) 1000 [50, 10]) (with5 hold (130, 128) 1030 [110, 10])
    , withLive (with5 hold (200, 198) 1103 [250, 12]) (with5 rotate (230, 210) 1127 [310, 12]) ]
  check "each stop prints the pool in words, whether the displayed record or shadow changed, the frame rate, and per interval (its two reads, since the stop before) the completion lag, Root cycles per output frame and display interrupts per input frame"
    (decodedLiveView liveRun ==
      [ "live view at stop 0: " ++ sampleText (sampleOf hold)
          ++ "; displayed record and main-plane shadow unchanged between the capture's two samples"
          ++ "; live-view frame rate: 60.00 fps (\916refills 30 over 0.50 s; implies a frame period of 200000 board ticks at 12 MHz): " ++ atSixty ++ " between the capture's two reads"
          ++ "; between the capture's two reads: completion lag 2 (was 2, change +0 over 0.50 s): " ++ bounded
          ++ "; Root cycles per output frame: 1.00 (30 cycles over 30 completions); display interrupts per input frame: 2.00 (60 commits over 30 refills)"
      , "live view at stop 1: " ++ sampleText (sampleOf hold)
          ++ "; changed between the capture's two samples: displayed record 0 (0x43386000) -> 1 (0x4342ec00), shadow 0x03386000 -> 0x0342ec00"
          ++ "; displayed record and main-plane shadow unchanged between stop 0 and this one"
          ++ "; live-view frame rate: 60.00 fps (\916refills 30 over 0.50 s; implies a frame period of 200000 board ticks at 12 MHz): " ++ atSixty ++ " between the capture's two reads"
          ++ "; between the capture's two reads: completion lag 20 (was 2, change +18 over 0.50 s): " ++ growing
          ++ "; Root cycles per output frame: 2.00 (24 cycles over 12 completions); display interrupts per input frame: 2.00 (60 commits over 30 refills)"
          ++ "; between stop 0 and this one: completion lag 2 (was 2, change +0 over ? s): " ++ bounded
          ++ "; Root cycles per output frame: 1.04 (73 cycles over 70 completions); display interrupts per input frame: 2.03 (142 commits over 70 refills)"
      , rootCyclesNote, commitsNote ]
      && [field "state" (field "second_sample" s) | s <- array (field "stops" (field "live_view" (json liveRun)))] == [String "HOLD", String "ROTATE"]
      && [field "root_cycles" (field "first_sample" s) | s <- array (field "stops" (field "live_view" (json liveRun)))] == [Number 1000, Number 1103]
      && [field "scanout_commits" (field "second_sample" s) | s <- array (field "stops" (field "live_view" (json liveRun)))] == [Number 120, Number 322]
      && null (decodedTerminal liveRun))
  -- LW1R captures: the same pool and shadow per pass, read under two plan orders (live view last,
  -- as lens-words-3, and after the first three lens windows, as lens-words-4), give the same passes.
  let lw1rDir = scratch </> "lw1r"
      lensRows = [(0x009504d4, 4, "lens word bf54"), (0x00950508, 4, "lens word bf88"), (0x00828230, 4, "detect row"), (0x009504dc, 4, "frame flag")]
      liveRows = [(liveAddress w, liveBytes w, livePurpose w) | w <- liveViewWindows]
      asPlan planRows = [(i, a, n, p) | (i, (a, n, p)) <- zip [0 ..] planRows]
  createDirectoryIfMissing True (lw1rDir </> "ram")
  forM_ (zip3 [0 :: Int ..] [hold, rotate] [(100, 98), (140, 120)]) $ \(pass, (pool, shadowWord), (refills, completions)) -> do
    B.writeFile (lw1rDir </> captureName pass 0x016fed28) pool
    B.writeFile (lw1rDir </> captureName pass 0x0096bb9c) (le32 shadowWord)
    B.writeFile (lw1rDir </> captureName pass 0x01703080) (le32 refills <> le32 completions)
  -- The transport's journal times the counter window: 0.5 s between the passes; as on the body,
  -- each pass-start's session clock is the host clock the journal stamps.
  let lw1rJournal base sessionClock = C.pack (unlines (concat
        [ [ show (1 :: Int, "camera" :: String, show tick, "pass-start" :: String, "pass=" ++ show pass ++ ";clock-ns=" ++ show (sessionClock pass tick))
          , show (1 :: Int, "camera" :: String, show (tick + 1000), "ram-read" :: String, "pass=" ++ show pass ++ ";index=5;address=0x01703080;length=8;purpose=reserve;sha256=00") ]
        | (pass, tick) <- [(0 :: Int, base :: Integer), (1, base + 500000000)] ]))
  B.writeFile (lw1rDir </> "journal.v1") (lw1rJournal 1000000000 (\_ tick -> tick))
  lastOrder <- liveViewPasses (asPlan (lensRows ++ liveRows)) lw1rDir
  earlyOrder <- liveViewPasses (asPlan (take 3 lensRows ++ liveRows ++ drop 3 lensRows)) lw1rDir
  check "an LW1R capture's live-view windows are found by address: first or last in the plan, the same passes"
    (map sampleText lastOrder == map sampleText earlyOrder && map sampleText earlyOrder == map (sampleText . sampleOf) [hold, rotate])
  check "an LW1R capture's completion lag is timed from the journal between passes"
    (case earlyOrder of
       [p0, p1] -> lagText Nothing p0 == "completion lag 2" && lagText (Just p0) p1 == "completion lag 20 (was 2, change +18 over 0.50 s): " ++ growing
         && frameRateText p0 p1 == Just ("live-view frame rate: 80.00 fps (\916refills 40 over 0.50 s; implies a frame period of 150000 board ticks at 12 MHz): " ++ neither)
       _ -> False)
  -- The same capture through an emulator transport: its session clock starts at 1 s and advances
  -- 1 us per reading (EmulatorUsb `emulatedClock`) while the journal's host clock runs on.
  let emulatedDir = scratch </> "lw1r-emulated"
  createDirectoryIfMissing True (emulatedDir </> "ram")
  forM_ [0 :: Int, 1] $ \pass -> forM_ [0x016fed28, 0x0096bb9c, 0x01703080] $ \address ->
    B.readFile (lw1rDir </> captureName pass address) >>= B.writeFile (emulatedDir </> captureName pass address)
  B.writeFile (emulatedDir </> "journal.v1") (lw1rJournal 746430501025716 (\pass _ -> 1000057000 + 1000 * toInteger pass))
  emulatedPasses <- liveViewPasses (asPlan (lensRows ++ liveRows)) emulatedDir
  check "a capture whose journal shows an emulated session clock labels its frame rate host time, valid on the body only, and judges no model"
    (case emulatedPasses of
       [p0, p1] -> frameRateText p0 p1 == Just ("live-view frame rate: 80.00 fps (\916refills 40 over 0.50 s; implies a frame period of 150000 board ticks at 12 MHz): "
                     ++ "host time: valid on the body only; this capture's transport kept an emulated session clock and emulation runs slower than real time, so neither model is judged")
         && all sampleEmulatedClock emulatedPasses && not (any sampleEmulatedClock earlyOrder)
       _ -> False)
  -- The bank's panic record (RBPN) with core 0's mark task 43's record and the panic bit, and no
  -- trace panic record: the plan reads it after the terminal mark, every resume plan too.
  let panicSymbols = parsed ([(a, if n == "rb_unit_halt_record" then 0x18 else s, n) | (a, s, n) <- imageSymbols]
                             ++ [(0x00be0000, 4, "rb_unit_terminal"), (0x00be0004, 8, "rb_unit_terminal_mark"), (0x00be000c, 0x18, "rb_unit_panic_record")])
      bankPanicked w
        | windowRole w == HaltRecord "rb_unit_panic_record" = B.concat (map le32 [0x4e504252, 0x00b01234, 77, 5, 0x00ac1500, 0])
        | windowRole w == HaltRecord "rb_unit_terminal" = le32 1
        | windowRole w == HaltRecord "rb_unit_terminal_mark" = le32 0x4006083d <> le32 0
        | otherwise = qHalt False w
  panicFull <- either fail pure (planWindows PlanFull panicSymbols)
  panicResume <- either fail pure (resumePlan 60 panicFull)
  check "the plan reads the bank's panic record after the terminal mark, and a resume plan reads the terminal windows"
    ([windowRole w | w <- take 4 (drop 16 panicFull)]
        == map HaltRecord ["rb_unit_terminal", "rb_unit_terminal_mark", "rb_unit_panic_record", "rb_unit_halt_record"]
      && all (\name -> any ((== HaltRecord name) . windowRole) panicResume) ["rb_unit_terminal", "rb_unit_terminal_mark", "rb_unit_panic_record", "rb_unit_halt_record"])
  bankPanic <- decodeStops "bank-panic" panicSymbols panicFull [bankPanicked]
  check "a bank panic record and a panic mark lead the alerts with C1 PANIC, core, task, and the record's location when no pc is kept"
    (decodedDecision bankPanic == StopNow
      && decodedTerminal bankPanic == ["C1 PANIC at stop 0: core 0, task 43, pc ? (bank panic record: location 0x00b01234)"])
  check "storage untrusted is reported with the first refusal and an alert"
    (field "set" (field "storage_untrusted" bj) == Bool True
      && [map (`field` c) ["core", "count", "first_guard_site", "first_command", "first_detail"] | c <- array (field "cores" (field "storage_untrusted" bj))]
           == [[Number 0, Number 1, String "0x0390", String "0x00000080", String "0x00012340"]]
      && String "STORAGE UNTRUSTED on core 0: NAND issuer refusal(s)" `elem` array (field "alerts" bj)
      && decodedDecision body == StopNow
      && take 1 (map toJSON (decodedTerminal body)) == take 1 (array (field "alerts" bj))
      && [isPrefixOf "C1 PANIC at stop 0: core 0, task " a && isSuffixOf ", pc 0x00acc000" a | a <- take 1 (decodedTerminal body)] == [True]
      && drop 1 (decodedTerminal body) == ["CPU EXCEPTION on core 1: data-abort at pc 0x00acd000 (2 in all)"]
      && field "set" (field "storage_untrusted" (json emulator)) == Bool False && null (array (field "alerts" (json emulator))))
  check "a budgeted site reports every refusal counted and the ring budget hit"
    ([ map (`field` c) ["core", "count", "ring_records", "budget_hit"]
     | s <- array (field "budgeted_sites" bj), field "site" s == String "0x0385", c <- array (field "cores" s) ]
        == [[Number 0, Number 12, Number 16, Bool True]])
  let refusalCores j = array (field "cores" (field "refusals" j))
      refusalSite j site = [ map (`field` c) ["core", "records", "count", "budget_hit"]
                           | s <- array (field "sites" (field "refusals" j)), field "site" s == String site, c <- array (field "cores" s) ]
  check "the refusal area keeps each refusal site's first four records, with the budget hit and every call counted"
    (map (\c -> map (`field` c) ["committed", "claimed", "dropped"]) (refusalCores bj) == [map Number [6, 6, 0], map Number [2, 2, 0]]
      && [(field "kind" e, field "site" e) | c <- take 1 (refusalCores bj), e <- array (field "records" c)]
           == [(String "completion-timeout", String "0x0701")] ++ concat (replicate 2 [(String "retained-enter", String "0x0385"), (String "persist-refused", String "0x0385")])
              ++ [(String "storage-untrusted", String "0x0390")]
      && refusalSite bj "0x0385" == [[Number 0, Number 4, Number 12, Bool True]]
      && refusalSite bj "0x0390" == [[Number 0, Number 1, Null, Bool False]]
      && [(field "exceptions" s, map (`field` c) ["core", "records", "count", "budget_hit"]) | s <- array (field "sites" (field "refusals" bj)), field "site" s == String "0x0000", c <- array (field "cores" s)]
           == [(Bool True, [Number 1, Number 2, Number 2, Bool False])]
      && all (\c -> null (array (field "records" c))) (refusalCores (json emulator)))
  fullArea <- decodeBytes "refusal-area-full" (contentWith 0x1500 (setWord 0x68f8 3 bodyTrace)) (const True)
  check "records the full refusal area dropped raise an alert"
    (String "REFUSAL AREA FULL on core 0: 3 refusal record(s) of sites within their budget were not kept" `elem` array (field "alerts" (json fullArea)))

  -- The expected guard set: from the body's decode as if it were the emulator's for route-a stop menu.
  expected <- either fail pure (expectFrom "route-a" "menu" bj)
  let siteRows e = [(siteCore s, siteName s, siteExceptions s, siteCount s) | s <- expectedSites e]
      checked e d = either (const Nothing) Just (checkGuards [] e (json d))
      noCheck = GuardCheck [] [] [] [] [] []
      unexpectedOf e d = maybe [] checkUnexpected (checked e d)
      what v = map (`field` v) ["what", "core", "site", "count", "dropped"]
  check "expect lists every refusal site that fired, per core, with its count"
    (siteRows expected == [(0, "0x0385", False, 12), (0, "0x0390", False, 1), (0, "0x0701", False, 1), (1, "0x0000", True, 2)]
      && expectedHeapBreak expected == Just 0x00a00000)
  check "expect records zero rejected calls as the expected value, and a file without it reads as zero"
    (expectedRejected expected == 0
      && map (field "rejected") (array (field "expected" (either (const Null) id (eitherDecodeStrict' (renderExpected [expected]))))) == [Number 0]
      && parseExpected "{\"expected\":[{\"route\":\"r\",\"stop\":\"s\",\"cores\":[]}]}"
           == Right [expected { expectedRoute = "r", expectedStop = "s", expectedSites = [], expectedHeapBreak = Nothing }])
  check "an expected file round-trips, merges by route and stop, and selects by stop"
    (parseExpected (renderExpected [expected]) == Right [expected]
      && map expectedRoute (mergeExpected expected { expectedSites = [] } [expected, expected { expectedRoute = "route-b" }]) == ["route-b", "route-a"]
      && selectExpected "menu" Nothing [expected] == Right expected
      && isLeft (selectExpected "menu" Nothing [expected, expected { expectedRoute = "route-b" }])
      && selectExpected "menu" (Just "route-b") [expected, expected { expectedRoute = "route-b" }] == Right expected { expectedRoute = "route-b" }
      && isLeft (selectExpected "playback" Nothing [expected]))
  check "a read that fired only the expected sites is clean"
    (fmap (\c -> (guardUnexpected c, length (checkOver c), length (checkQuiet c))) (checked expected body) == Just (False, 0, 0)
      && field "verdict" (field "expected_guards" (withGuardCheck "e.json" expected (maybe noCheck id (checked expected body)) bj)) == String "clean")
  check "expect fixes the callers and descriptors of the records the emulator kept"
    ([sort (nub (map fst (siteFixed s))) | s <- expectedSites expected, siteName s == "0x0385"] == [["persist-refused", "retained-enter"]]
      && parseExpected (renderExpected [expected]) == Right [expected])
  check "a site firing more often than expected is reported with both counts and is not unexpected"
    (let fewer = expected { expectedSites = [s { siteCount = if siteName s == "0x0385" then 5 else siteCount s } | s <- expectedSites expected] }
     in fmap (\c -> (guardUnexpected c, [map (`field` o) ["site", "count", "expected_count"] | o <- checkOver c])) (checked fewer body)
          == Just (False, [[String "0x0385", Number 12, Number 5]]))
  -- Two scenario inputs after playback: the charger's charge done (the body's decode: 0x0385
  -- fired 12 times) and not done (0x0385 20 times, and 0x0396 4 times), merged per site.
  let withCount name n e = e { expectedSites = [s { siteCount = if siteName s == name then n else siteCount s } | s <- expectedSites e] }
      notDone = (withCount "0x0385" 20 expected) { expectedSites = expectedSites (withCount "0x0385" 20 expected) ++ [ExpectedSite 0 "0x0396" False 4 [] []], expectedHeapBreak = Just 0x00a01000 }
      merge label rowRanges e es = either (const []) id (mergeLabelled label rowRanges e es)
      labelled = merge "charge-not-done" [] notDone (merge "charge-done" [] expected [expected { expectedRoute = "route-b" }])
      allowedOf entries name = [(siteCount s, siteAllowed s) | e <- entries, expectedRoute e == "route-a", s <- expectedSites e, siteName s == name]
      matchLines e d = maybe [] (map fst . checkMatches) (checked e d)
      withRanges doneRange notDoneRange =
        last (merge "charge-not-done" [("0x0385", fst notDoneRange, snd notDoneRange)] (withCount "0x0385" (fst notDoneRange) expected)
                (merge "charge-done" [("0x0385", fst doneRange, snd doneRange)] (withCount "0x0385" (fst doneRange) expected) []))
      unexpectedWhat e d = [field "what" u | u <- unexpectedOf e d]
  check "expect merges labelled captures into per-site ranges, 0..0 where an input did not fire a site, replacing only the same label"
    (allowedOf labelled "0x0385" == [(20, [Range "charge-done" 12 12, Range "charge-not-done" 20 20])]
      && allowedOf labelled "0x0396" == [(4, [Range "charge-done" 0 0, Range "charge-not-done" 4 4])]
      && allowedOf labelled "0x0390" == [(1, [Range "charge-done" 1 1, Range "charge-not-done" 1 1])]
      && [(expectedHeapBreak e, map fst (expectedLabels e)) | e <- labelled, expectedRoute e == "route-a"] == [(Just 0x00a01000, ["charge-done", "charge-not-done"])]
      && map expectedRoute labelled == ["route-b", "route-a"]
      && allowedOf (merge "charge-done" [] (withCount "0x0385" 10 expected) labelled) "0x0385" == [(20, [Range "charge-not-done" 20 20, Range "charge-done" 10 10])]
      && parseExpected (renderExpected labelled) == Right labelled
      && allowedOf (merge "charge-done" [] expected [notDone]) "0x0396" == [])
  check "an allowed row gives the label a range from the code, refused when the capture's own count is outside it"
    (allowedOf [withRanges (10, 14) (20, 30)] "0x0385" == [(30, [Range "charge-done" 10 14, Range "charge-not-done" 20 30])]
      && isLeft (mergeLabelled "charge-done" [("0x0385", 13, 20)] expected [])
      && isLeft (mergeLabelled "charge-done" [("0x0396", 1, 3)] expected [])
      && isLeft (mergeLabelled "charge-done" [("0x0385", 14, 10)] expected [])
      && allowedOf [last (merge "charge-done" [("0x0396", 0, 3)] expected [])] "0x0396" == [])
  check "decode --expected accepts a count in a label's range and names the scenario inputs whose range holds it"
    (fmap (\c -> (guardUnexpected c, length (checkOver c))) (checked (withRanges (10, 14) (20, 30)) body) == Just (False, 0)
      && matchLines (withRanges (10, 14) (20, 30)) body == ["site 0x0385 on core 0 12: matches charge-done"]
      && matchLines (withRanges (10, 14) (12, 30)) body == ["site 0x0385 on core 0 12: matches charge-done and charge-not-done"]
      && matchLines (last labelled) body == ["site 0x0385 on core 0 12: matches charge-done", "site 0x0396 on core 0 0: matches charge-done"]
      && [field "matches" m | m <- array (field "scenario_matches" (field "expected_guards" (withGuardCheck "e.json" (last labelled) (maybe noCheck id (checked (last labelled) body)) bj)))]
           == [toJSON ["charge-done" :: String], toJSON ["charge-done" :: String]])
  check "a count over every label's limit is UNEXPECTED with the ranges, and raises an alert"
    (let over = withRanges (10, 11) (20, 30)
     in unexpectedWhat over body == [String "outside-range"]
          && matchLines over body == ["site 0x0385 on core 0 12: matches no scenario input (allowed 10..11 charge-done, 20..30 charge-not-done)"]
          && String "UNEXPECTED at stop menu: site 0x0385 on core 0 fired 12 time(s), outside every allowed range (10..11 charge-done, 20..30 charge-not-done)"
               `elem` array (field "alerts" (withGuardCheck "e.json" over (maybe noCheck id (checked over body)) bj)))
  check "a kept record whose caller is not among the site's fixed ones is UNEXPECTED, and raises an alert"
    (let moved = expected { expectedSites = [ if siteName s == "0x0385" then s { siteFixed = [(k, if k == "retained-enter" then w + 4 else w) | (k, w) <- siteFixed s] } else s
                                            | s <- expectedSites expected ] }
         records = [u | u <- unexpectedOf moved body, field "what" u == String "record"]
         out = withGuardCheck "e.json" moved (maybe noCheck id (checked moved body)) bj
     in not (null records) && all (\u -> field "kind" u == String "retained-enter" && field "site" u == String "0x0385") records
          && maybe False guardUnexpected (checked moved body)
          && any (\a -> case a of String t -> "UNEXPECTED at stop menu: site 0x0385 on core 0 kept a retained-enter record with 0x" `isInfixOf` show t; _ -> False)
                 (array (field "alerts" out))
          && [map (`field` k) ["site", "records", "count"] | k <- array (field "kept_records" (field "expected_guards" out)), field "site" k == String "0x0385"]
               == [[String "0x0385", Number 4, Number 12]])
  -- Two reads of one stop with no key between; the only change is the guard count.
  let quietBody = setWord 0x68b0 2288 bodyTrace
      guardCounted n = setWord (0x2940 + 4 * 416) n quietBody
      sameStop e = [(0, e), (1, e)]
      readingFor d = field "reading" (field "core0_reading" (field "stack_marks" (json d)))
  twoReads <- decodeStops "same-stop-increase" symbols full [contentWith 0x1500 quietBody, contentWith 0x1500 (guardCounted 13)]
  twoEqual <- decodeStops "same-stop-equal" symbols full [contentWith 0x1500 quietBody, contentWith 0x1500 quietBody]
  check "a guard count that grows between two reads of one stop with no key between is UNEXPECTED whatever its range allows"
    (map (\u -> map (`field` u) ["what", "site", "core", "first_count", "second_count"]) (either (const []) id (sameStopChanges [] [(0, "held"), (1, "held")] (json twoReads)))
        == [[String "same-stop", String "0x0385", Number 0, Number 12, Number 13]]
      && either (const False) null (sameStopChanges [] [(0, "play"), (1, "held")] (json twoReads))
      && either (const False) null (sameStopChanges [] [(0, "held"), (1, "held")] (json twoEqual))
      && either (const False) null (sameStopChanges ["0x0385"] [(0, "held"), (1, "held")] (json twoReads))
      && either (const False) (any (\u -> field "what" u == String "same-stop") . checkUnexpected)
           (checkGuards (sameStop (withRanges (10, 14) (12, 30))) (withRanges (10, 14) (12, 30)) (json twoReads)))
  check "each stop names the charge label from stock's strobe state halfword (9: charge not done) and its counters' read clock"
    ([(field "strobe_state" st, field "charge_label" st, field "counters_clock_ns" st) | st <- array (field "stops" (json twoEqual))]
        == replicate 2 (Number 9, String "charge-not-done", Number 99)
      && readingFor twoEqual == String "predicted")
  -- Core 0's handler mark at the tiers' boundaries. C1's painted_use (lib.rs) over the area
  -- [0x70001000, 0x70002000), painted to the saved-SP word at 0x70001ffc, reads 4 untouched, 4,092
  -- with only the bottom word still painted, and the area's 4,096 once a nest overwrote that word:
  -- up to 2,528 B predicted; up to 3,072 B a third level joined (reported, not a stop); 3,073 ..
  -- 4,095 B unexpected; 4,096 B stops the session immediately.
  handlerRuns <- forM [2528, 2529, 3072, 3073, 4092, 4096] $ \used ->
    (,) used <$> decodeBytes ("handler-mark-" ++ show used) (contentWith 0x1500 (setWord 0x68b0 used emulatorTrace)) (const True)
  let handlerAlerts d = [a | String a <- array (field "alerts" (json d)), "handler mark" `isInfixOf` show a]
      tierOf (used, d) = (used, readingFor d, decodedDecision d, length (handlerAlerts d))
  check "core 0's handler readings: 2,528 B predicted; 2,529 and 3,072 B a third level joined, not UNEXPECTED; 3,073 and 4,092 B UNEXPECTED without stopping now; the full-area 4,096 B stops now"
    (map tierOf handlerRuns
       == [ (2528, String "predicted", Continue, 0), (2529, String "third-level", Continue, 1), (3072, String "third-level", Continue, 1)
          , (3073, String "unexpected", Unexpected, 1), (4092, String "unexpected", Unexpected, 1), (4096, String "full-area", StopNow, 1) ])
  check "the handler line and alerts name each reading: predicted, a third level joined, deeper than any run inside the analysed bound, stop now"
    (map (decodedHandlerLine . snd) (take 2 handlerRuns)
        == [ Just "handler: core 0 mark 2528 B, predicted, up to 2528 B: the priority-10 handler on the scanout chain at level 2"
           , Just "handler: core 0 mark 2529 B, above the predicted 2528 B: a third level joined (reported, not a stop)" ]
      && map (map T.unpack . handlerAlerts . snd) (drop 1 handlerRuns)
       == [ ["HANDLER STACK at stop 0 (" ++ (scratch </> "handler-mark-2529") ++ "): core 0's handler mark 2529 B, above the predicted 2528 B and up to 3072 B: a third level joined (reported, not a stop)"]
          , ["HANDLER STACK at stop 0 (" ++ (scratch </> "handler-mark-3072") ++ "): core 0's handler mark 3072 B, above the predicted 2528 B and up to 3072 B: a third level joined (reported, not a stop)"]
          , ["UNEXPECTED at stop 0 (" ++ (scratch </> "handler-mark-3073") ++ "): core 0's handler mark 3073 B, above 3072 B and below the 4096 B area: deeper than any run, inside the analysed bound"]
          , ["UNEXPECTED at stop 0 (" ++ (scratch </> "handler-mark-4092") ++ "): core 0's handler mark 4092 B, above 3072 B and below the 4096 B area: deeper than any run, inside the analysed bound"]
          , ["HANDLER STACK at stop 0 (" ++ (scratch </> "handler-mark-4096") ++ "): core 0's handler mark 4096 B is the whole 4096 B area [0x70001000, 0x70002000): a nest reached its bottom"] ])
  risingMarks <- decodeStops "handler-mark-rising" symbols full [contentWith 0x1500 (setWord 0x68b0 m emulatorTrace) | m <- [2288, 2416, 2600]]
  check "a handler mark rising between stops is no event: predicted to a third level is reported once, not UNEXPECTED"
    (decodedDecision risingMarks == Continue && readingFor risingMarks == String "third-level"
      && map T.unpack (handlerAlerts risingMarks)
           == ["HANDLER STACK at stop 2 (" ++ (scratch </> "handler-mark-rising-2") ++ "): core 0's handler mark 2600 B, above the predicted 2528 B and up to 3072 B: a third level joined (reported, not a stop)"])

  -- The charger guard 0x0396 (counter 434) between reads of one route: idle (boot: 2 refusals, from
  -- 0x6b6430 and 0x6b6234 with descriptor 0x7cbc28), PLAY sequences, keyless holds. Each read is
  -- (count, strobe state, counters' read clock in s); 8 = charge done, 9 and 10 = not done, 10 = a
  -- restart waiting on the flash service's hold mask.
  let notDoneRow = Row "0x0396" "charge-not-done" 0 3 Nothing 0 (Just (10, 1))
      doneRow = Row "0x0396" "charge-done" 0 0 (Just (1, 120)) 1 Nothing
      fixedCharger = [("persist-refused", 0x007cbc28), ("retained-enter", 0x006b6234), ("retained-enter", 0x006b6430)]
      chargerEntry stop events = Expected "c1" stop [ExpectedSite 0 "0x0396" False 2 [Range "charge-done" 2 2, Range "charge-not-done" 2 2] fixedCharger]
        Nothing 0 [("charge-done", Nothing), ("charge-not-done", Nothing)] events [doneRow, notDoneRow] [("charge-not-done", "partial: to play-2")]
      hexText v = T.pack (hex8 v)
      chargerRecord kind w0 w1 = object ["site" .= T.pack "0x0396", "kind" .= T.pack kind, "words" .= [hexText w0, hexText w1]]
      bootRecords caller descriptor =
        [ chargerRecord "retained-enter" 0x006b5b40 caller, chargerRecord "persist-refused" 0x3f50001e descriptor
        , chargerRecord "retained-enter" 0x006b5b40 0x006b6234, chargerRecord "persist-refused" 0x3f50001e 0x007cbc28 ]
      chargerDoc :: Bool -> [Value] -> [(Integer, Maybe Integer, Maybe Integer)] -> Value
      chargerDoc emulated records readings = object
        [ "budgeted_sites" .= [object ["site" .= T.pack "0x0396", "counter" .= (434 :: Int)]]
        , "refusals" .= object
            [ "sites" .= [object ["site" .= T.pack "0x0396", "exceptions" .= False, "cores" .= [object ["core" .= (0 :: Int), "records" .= length records, "count" .= (case readings of [] -> 0; _ -> (\(n, _, _) -> n) (last readings) :: Integer)]]]]
            , "cores" .= [object ["core" .= (0 :: Int), "dropped" .= (0 :: Int), "records" .= records]] ]
        , "stops" .= [ object [ "stop" .= k, "counters" .= [object ["core" .= (0 :: Int), "index" .= (434 :: Int), "value" .= n]]
                              , "strobe_state" .= st, "charge_label" .= (st >>= \s -> if s == 8 then Just (T.pack "charge-done") else if s `elem` [9, 10] then Just (T.pack "charge-not-done") else Nothing)
                              , "counters_clock_ns" .= ((* 1000000000) <$> seconds), "emulated_clock" .= emulated ]
                     | (k, (n, st, seconds)) <- zip [0 :: Int ..] readings ] ]
      route stops = zip [0 :: Int ..] [chargerEntry name events | (name, events) <- stops]
      chargerCheckWith emulated stops readings = checkGuards (route stops) (snd (last (route stops))) (chargerDoc emulated (bootRecords 0x006b6430 0x007cbc28) readings)
      chargerCheck = chargerCheckWith False
      verdictsWith emulated stops readings = either (const []) (\c -> [(field "what" u, field "allowed_min" u, field "allowed_max" u) | u <- checkUnexpected c]) (chargerCheckWith emulated stops readings)
      verdicts = verdictsWith False
      clean stops readings = either (const False) (not . guardUnexpected) (chargerCheck stops readings)
      interval lo hi = (String "interval", Number lo, Number hi)
      playRoute = [("idle", 0), ("play", 1), ("half-press", 0)]
  check "a charger row parses from expect's --row text and round-trips through the expected file with the events and the note"
    (rowFromText "charge-not-done" "0x0396=0..3,pending=10+1" == Right notDoneRow
      && rowFromText "charge-done" "0x0396=0..0,per=1/120,leaving=1" == Right doneRow
      && isLeft (rowFromText "charge-done" "0x0396=3..1") && isLeft (rowFromText "charge-done" "0x0396=0..0,per=1/0")
      && parseExpected (renderExpected [chargerEntry "play" 1]) == Right [chargerEntry "play" 1])
  check "expect --label keeps each label's rows and note and replaces the same label's"
    (let base = (chargerEntry "play" 1) { expectedLabels = [], expectedRows = [doneRow { rowLabel = "x" }], expectedNotes = [("x", "first")] }
         once = either (const []) id (mergeLabelled "charge-done" [] base [])
         twice = either (const []) id (mergeLabelled "charge-not-done" [] base { expectedRows = [notDoneRow], expectedNotes = [] } once)
         again = either (const []) id (mergeLabelled "charge-done" [] base { expectedRows = [doneRow { rowMax = 1 }] } twice)
     in map expectedRows twice == [[doneRow, notDoneRow]] && map expectedNotes twice == [[("charge-done", "first")]]
          && map expectedRows again == [[notDoneRow, doneRow { rowMax = 1 }]] && map expectedEvents again == [1])
  check "charge not done: up to 3 refusals over a PLAY sequence are in range"
    (clean playRoute [(2, Just 9, Just 0), (5, Just 9, Just 30), (5, Just 9, Just 60)]
      && clean playRoute [(2, Just 9, Just 0), (2, Just 9, Just 30), (2, Just 9, Just 60)])
  check "charge not done: 4 refusals over one PLAY sequence are UNEXPECTED, with the bound and an alert"
    (verdicts playRoute [(2, Just 9, Just 0), (6, Just 9, Just 30), (6, Just 9, Just 60)] == [interval 0 3]
      && either (const False) (\c -> any (\a -> "site 0x0396 on core 0 changed by +4 from capture 0 (idle; charge-not-done, strobe state 9) to capture 1 (play; charge-not-done, strobe state 9), outside the allowed 0..3 (1 event sequence(s), 30 s of read clock)" `isInfixOf` show a)
                                      (array (field "alerts" (withGuardCheck "e.json" (chargerEntry "half-press" 0) c (chargerDoc False [] [])))))
           (chargerCheck playRoute [(2, Just 9, Just 0), (6, Just 9, Just 30), (6, Just 9, Just 60)]))
  check "charge not done: a refusal with no event between the reads is UNEXPECTED"
    (verdicts playRoute [(2, Just 9, Just 0), (5, Just 9, Just 30), (6, Just 9, Just 60)] == [interval 0 0])
  check "charge done: none per PLAY sequence, at most one per 120 s of read clock with no event"
    (clean [("idle", 0), ("held", 0)] [(2, Just 8, Just 0), (3, Just 8, Just 100)]
      && verdicts [("idle", 0), ("held", 0)] [(2, Just 8, Just 0), (4, Just 8, Just 100)] == [interval 0 1]
      && clean [("idle", 0), ("held", 0)] [(2, Just 8, Just 0), (4, Just 8, Just 240)]
      && verdicts [("idle", 0), ("held", 0)] [(2, Just 8, Just 0), (5, Just 8, Just 240)] == [interval 0 2]
      && clean playRoute [(2, Just 8, Just 0), (3, Just 8, Just 10), (3, Just 8, Just 20)]
      && verdicts playRoute [(2, Just 8, Just 0), (4, Just 8, Just 10), (4, Just 8, Just 20)] == [interval 0 1]
      && verdicts [("idle", 0), ("held", 0)] [(2, Just 8, Just 0), (3, Just 8, Just 0)] == [interval 0 0])
  check "charge done: two reads of one stop 130 s apart may differ by the stop timer's refusals, not more"
    (clean [("held", 0), ("held", 0)] [(2, Just 8, Just 0), (4, Just 8, Just 130)]
      && verdicts [("held", 0), ("held", 0)] [(2, Just 8, Just 0), (5, Just 8, Just 130)] == [interval 0 2])
  check "charge done to not done between reads: at most one extra"
    (clean [("idle", 0), ("held", 0)] [(2, Just 8, Just 0), (4, Just 9, Just 10)]
      && verdicts [("idle", 0), ("held", 0)] [(2, Just 8, Just 0), (5, Just 9, Just 10)] == [interval 0 2]
      && verdicts [("idle", 0), ("held", 0)] [(2, Just 8, Just 0), (4, Just 8, Just 10)] == [interval 0 1]
      && clean playRoute [(2, Just 8, Just 0), (6, Just 9, Just 10), (6, Just 9, Just 20)]
      && verdicts playRoute [(2, Just 8, Just 0), (8, Just 9, Just 10), (8, Just 9, Just 20)] == [interval 0 5])
  check "a read showing strobe state 10 (a restart waiting) allows one more with no event in the next interval"
    (clean playRoute [(2, Just 9, Just 0), (4, Just 10, Just 30), (5, Just 9, Just 60)]
      && verdicts playRoute [(2, Just 9, Just 0), (4, Just 10, Just 30), (6, Just 9, Just 60)] == [interval 0 1]
      && verdicts playRoute [(2, Just 9, Just 0), (4, Just 9, Just 30), (5, Just 9, Just 60)] == [interval 0 0])
  check "reads without the strobe state may be under any row; an absent or emulated clock counts one period per interval"
    (clean playRoute [(2, Nothing, Nothing), (7, Nothing, Nothing), (9, Nothing, Nothing)]
      && verdicts playRoute [(2, Nothing, Nothing), (8, Nothing, Nothing), (8, Nothing, Nothing)] == [interval 0 5]
      && verdicts playRoute [(2, Nothing, Nothing), (7, Nothing, Nothing), (10, Nothing, Nothing)] == [interval 0 2]
      && verdicts [("idle", 0), ("held", 0)] [(2, Just 8, Nothing), (4, Just 8, Nothing)] == [interval 0 1]
      && verdictsWith True [("idle", 0), ("held", 0)] [(2, Just 8, Just 0), (3, Just 8, Just 1000)] == []
      && verdictsWith True [("idle", 0), ("held", 0)] [(2, Just 8, Just 0), (4, Just 8, Just 1000)] == [interval 0 1])
  check "the first named read's charger count outside every label's boot range is UNEXPECTED"
    (verdicts playRoute [(3, Just 9, Just 0), (5, Just 9, Just 30), (5, Just 9, Just 60)] == [(String "outside-range", Null, Null)])
  check "a charger record with another caller or descriptor than the fixed ones is UNEXPECTED; one with them is clean"
    (let recordCheck caller descriptor = either (const []) (\c -> [(field "kind" u, field "word" u) | u <- checkUnexpected c, field "what" u == String "record"])
           (checkGuards (route playRoute) (chargerEntry "half-press" 0) (chargerDoc False (bootRecords caller descriptor) [(2, Just 9, Just 0), (5, Just 9, Just 30), (5, Just 9, Just 60)]))
     in recordCheck 0x006b6430 0x007cbc28 == []
          && recordCheck 0x006b6438 0x007cbc28 == [(String "retained-enter", String "0x006b6438")]
          && recordCheck 0x006b6430 0x007cbc2c == [(String "persist-refused", String "0x007cbc2c")])
  -- One extra site: core 0's refusal slot 6 holds a persist refusal at 0x0391, committed 7.
  let slot6 = 0x6900 + 6 * 16
      extraTrace = foldr (\(at, v) t -> setWord at v t) bodyTrace
        [(slot6, 0x200), (slot6 + 4, 0x0391 + 5 * 0x10000 + 43 * 0x1000000), (slot6 + 8, 0x10f30002), (slot6 + 12, 0x10000), (0xbc, 7), (0x68f0, 7)]
  extra <- decodeBytes "expected-extra-site" (contentWith 0x1500 extraTrace) (const True)
  check "a site outside the expected set is UNEXPECTED with its core, count and first kept records, and raises an alert"
    (map what (unexpectedOf expected extra) == [[String "site", Number 0, String "0x0391", Number 1, Null]]
      && [length (array (field "records" u)) | u <- unexpectedOf expected extra] == [1]
      && maybe False guardUnexpected (checked expected extra)
      && let out = withGuardCheck "e.json" expected (maybe noCheck id (checked expected extra)) (json extra)
         in field "verdict" (field "expected_guards" out) == String "unexpected"
              && String "UNEXPECTED at stop menu: site 0x0391 on core 0 fired 1 time(s)" `elem` array (field "alerts" out))
  check "a full refusal area is UNEXPECTED even when every site is expected"
    (map what (unexpectedOf expected fullArea) == [[String "refusal-area-full", Number 0, Null, Null, Number 3]]
      && maybe False guardUnexpected (checked expected fullArea))
  rejectedBody <- decodeBytes "expected-rejected" (contentWith 0x1500 (setWord 0xe4 2 bodyTrace)) (const True)
  check "a core's nonzero rejected count is UNEXPECTED with the core and count, and raises an alert"
    (map (\u -> map (`field` u) ["what", "core", "count", "expected", "first_stop"]) (unexpectedOf expected rejectedBody)
        == [[String "rejected", Number 1, Number 2, Number 0, Number 0]]
      && maybe False guardUnexpected (checked expected rejectedBody)
      && String "UNEXPECTED at stop menu: core 1 rejected 2 normal-operation call(s) for out-of-range arguments (expected 0), first at capture 0"
           `elem` array (field "alerts" (withGuardCheck "e.json" expected (maybe noCheck id (checked expected rejectedBody)) (json rejectedBody)))
      && fmap (\c -> null [() | u <- checkUnexpected c, field "what" u == String "rejected"]) (checked expected body) == Just True)
  -- The FIFO-control guard 0x0397 (counter 435): core 0's refusal slot 6 holds its RetainedEnter
  -- (0x0064c5e0, the contaminated local `value`) by task 43, committed 7; counter `n`. 0xfff87351
  -- is the Q-halt run's value: 0xfff84040 (channel 1's base) | 0x3311.
  let fifoTrace value n = foldr (\(at, v) t -> setWord at v t) bodyTrace
        [(slot6, 0x210), (slot6 + 4, 0x0397 + 1 * 0x10000 + 43 * 0x1000000), (slot6 + 8, 0x0064c5e0), (slot6 + 12, value), (0xbc, 7), (0x68f0, 7), (0x2940 + 4 * 435, n)]
      fifoUnexpected d = [u | u <- maybe [] checkUnexpected (checked expected d), field "site" u == String "0x0397"]
  fifoRuns <- forM [(0xfff87351, 1), (0xfff87351, 5000), (0x60003353, 1)] $ \(value, n) ->
    decodeBytes ("fifo-" ++ hex8 value ++ "-" ++ show n) (contentWith 0x1500 (fifoTrace value n)) (const True)
  let fifoAlerts d = [a | a <- array (field "alerts" (json d)), "FIFO-control" `isInfixOf` show a]
      fifoHead n = "FIFO-control guard fired " ++ show (n :: Int) ++ " time(s), each storing stock's clean value; expected on a body session: many firings"
        ++ " (emulator: about 1 per 7,200 stores; the panel link stores continuously); the ring keeps the first 8 records per core, the count continues; channel and caller not recorded"
  check "the decoder reports the FIFO-control guard's count and, per kept firing, the task and the value, channel and caller not recorded"
    (map (field "count" . field "fifo_control" . json) fifoRuns == map Number [1, 5000, 1]
      && concatMap fifoAlerts (take 1 fifoRuns)
           == [toJSON (fifoHead 1 ++ "; task 43 value 0xfff87351 (residue looks like channel 1 base 0xfff84040, inferred): stock's interrupt window on the body")]
      && [map (`field` f) ["task", "value", "channel", "caller"] | d <- take 1 fifoRuns, f <- array (field "firings" (field "fifo_control" (json d)))]
           == [[Number 43, String "0xfff87351", String "not recorded", String "not recorded"]]
      && field "count" (field "fifo_control" bj) == Number 0 && null (fifoAlerts body))
  check "a value whose upper bits match no channel base gets no channel reading"
    (concatMap fifoAlerts (drop 2 fifoRuns)
       == [toJSON (fifoHead 1 ++ "; task 43 value 0x60003353: stock's interrupt window on the body")])
  check "0, 1 and 5,000 FIFO-control firings are all clean: never an unexpected site, never a count limit"
    (all (\d -> null (fifoUnexpected d) && maybe False (not . guardUnexpected) (checked expected d)) (body : fifoRuns))

  -- The heap break against the emulator's, per named stop: image base 0x00aca400 (the fixed body
  -- at 0x00aca420 less its 32-byte record), the emulator's break 0x00a00000 at route stop menu.
  let heapRows e d = either (const []) (map heapRowJson) (checkHeap [(0, e)] (json d))
      heapAlerts e d = either (const []) (\found -> [a | Just a <- map heapRowAlert found]) (checkHeap [(0, e)] (json d))
      decodeHeap name value = decodeBytes name (withHeap value (contentWith 0x1500 bodyTrace)) (const True)
  oneIncrement <- decodeHeap "heap-one-increment" 0x00a01000
  overIncrement <- decodeHeap "heap-over-increment" 0x00a01004
  belowEmulator <- decodeHeap "heap-below" 0x009ff000
  check "the decoder prints the heap break and margin at each stop"
    (map (`field` field "heap" bj) ["image_base", "break", "margin"] == [String "0x00aca400", String "0x00a00000", Number 0xca400]
      && [map (`field` s) ["stop", "break", "margin"] | s <- array (field "stops" (field "heap" (json oneIncrement)))] == [[Number 0, String "0x00a01000", Number 0xc9400]])
  check "a break up to one increment above the emulator's, or below it, is beside it and not UNEXPECTED"
    (null (heapAlerts expected body) && null (heapAlerts expected oneIncrement) && null (heapAlerts expected belowEmulator)
      && [map (`field` r) ["break", "margin", "expected_break", "expected_margin", "above_expected", "unexpected"] | r <- heapRows expected oneIncrement]
           == [[String "0x00a01000", Number 0xc9400, String "0x00a00000", Number 0xca400, Number 0x1000, Bool False]]
      && [field "above_expected" r | r <- heapRows expected belowEmulator] == [Number (-0x1000)])
  check "a break more than one increment above the emulator's is UNEXPECTED, with both breaks and margins"
    (heapAlerts expected overIncrement
       == ["UNEXPECTED at stop 0 (menu): heap break 0x00a01004 is 4100 B above the emulator's 0x00a00000 (margin 824316 B against 828416 B), more than one 0x1000 increment"]
      && let out = withHeapCheck "e.json" (either (const []) id (checkHeap [(0, expected)] (json overIncrement))) (json overIncrement)
         in field "verdict" (field "expected_heap" out) == String "unexpected"
              && any (\a -> "heap break 0x00a01004" `isInfixOf` show a) (array (field "alerts" out)))
  heapStop1 <- source "heap-stop-1" full [(0, content bodyTrace, const True)]
  heapStop2 <- source "heap-stop-2" resume [(0, withHeap 0x00a03000 (content bodyTrace), const True)]
  case decodeWith [heapStop1, heapStop2] of
    Left e -> check ("two heap stops decode: " ++ e) False
    Right d -> do
      let boot = expected { expectedStop = "boot" }
          later = expected { expectedStop = "play", expectedHeapBreak = Just 0x00a01000 }
          heapStops = either (const []) id (checkHeap [(0, boot), (1, later)] (json d))
      check "each named stop is checked against its own route stop's break"
        ([field "unexpected" (heapRowJson r) | r <- heapStops] == [Bool False, Bool True]
          && [field "route_stop" (heapRowJson r) | r <- heapStops] == [String "boot", String "play"]
          && [a | Just a <- map heapRowAlert heapStops] == ["UNEXPECTED at stop 1 (play): heap break 0x00a03000 is 8192 B above the emulator's 0x00a01000 (margin 816128 B against 824320 B), more than one 0x1000 increment"])

  -- The 30 s auto power-off override: armed when [0x956b8c] == 1, [0x9500ec] == 3 and the byte
  -- [0x96b465] != 1; a warning, never UNEXPECTED.
  armed <- decodeBytes "power-off-armed" (withPowerOff 1 3 0 (contentWith 0x1500 emulatorTrace)) (const True)
  lockedOut <- decodeBytes "power-off-byte-1" (withPowerOff 1 3 1 (contentWith 0x1500 bodyTrace)) (const True)
  let powerOff d = field "auto_power_off" (json d)
      armedWarning d = [a | String a <- array (field "alerts" (json d)), "auto power-off override ARMED" `isInfixOf` show a]
  check "the auto power-off override reads disarmed when its cells say so"
    (map (`field` powerOff body) ["read", "armed", "state"] == [Bool True, Bool False, String "disarmed"]
      && null (armedWarning body)
      && map (`field` powerOff lockedOut) ["armed", "state", "0x96b465"] == [Bool False, String "disarmed", Number 1])
  check "the armed override is reported per stop with a warning, not as UNEXPECTED"
    (map (`field` powerOff armed) ["armed", "state", "0x956b8c", "0x9500ec", "0x96b465"]
        == [Bool True, String "30 s auto power-off override ARMED", String "0x00000001", String "0x00000003", Number 0]
      && [field "state" s | s <- array (field "stops" (powerOff armed))] == [String "30 s auto power-off override ARMED"]
      && length (armedWarning armed) == 1 && decodedDecision armed == Continue)
  -- The UI's startup mode at 8 (the firmware-update screen), as the mode word 0x9500ec or as the
  -- pending mode 0x9500f8: STOP NOW, with the four words.
  let withPending pending bytesFor w = if windowRole w == LensCom "startup-mode" then B.concat (map le32 [3, 0, pending]) else bytesFor w
  updateMode <- decodeBytes "startup-mode-8" (withPowerOff 0 8 0 (contentWith 0x1500 emulatorTrace)) (const True)
  updatePending <- decodeBytes "startup-pending-8" (withPending 8 (withPowerOff 0 3 0 (contentWith 0x1500 emulatorTrace))) (const True)
  let startupAlerts d = [a | String a <- array (field "alerts" (json d)), "the firmware-update screen" `isInfixOf` show a]
  check "a startup mode or pending mode of 8 stops the session, naming the four words; mode 3 does not"
    (map decodedDecision [updateMode, updatePending, armed] == [StopNow, StopNow, Continue]
      && map length [startupAlerts updateMode, startupAlerts updatePending, startupAlerts armed] == [1, 1, 0]
      && any ("UI startup mode 3/3/0/8" `isInfixOf`) (map show (startupAlerts updatePending)))

  let cliSymbols = scratch </> "cli.symbols"
      cliPlan = scratch </> "cli.plan.json"
      cliDecoded = scratch </> "cli.decoded.json"
      cliExpected = scratch </> "cli.expected.json"
      cliDecode options captures = readProcessWithExitCode binary
        (["decode", cliSymbols, rangesPath, root, cliDecoded, "--sites", sitesPath] ++ options
          ++ concatMap (\s -> [sourceDirectory s, cliPlan]) captures) ""
      actionLines out = [l | l <- lines out, any (`isPrefixOf` l) ["OPERATOR:", "STOP NOW:"]]
      stoppedNow name need (code, out, err) = check name
        (code == ExitFailure 3 && null err && any (isInfixOf need) (lines out)
          && case actionLines out of [l] -> "STOP NOW:" `isPrefixOf` l && not ("full plan" `isInfixOf` out); _ -> False)
      withLens values bytesFor w = case lookup (windowRole w) values of
        Just ws -> B.concat (map le32 ws)
        Nothing -> bytesFor w
      storageOnly core = content (setWord (0xa8 + core * 0x40) 1 emulatorTrace)
      refusedOnly = content (setWord (0x2940 + 4 * 436) 1 emulatorTrace)
  B.writeFile cliSymbols (symbolsText imageSymbols)
  B.writeFile cliPlan (renderPlan header)
  normal <- source "cli-normal" header [(0, content emulatorTrace, const True)]
  (normalCode, normalOut, _) <- cliDecode [] [normal]
  check "a normal read succeeds without an operator action" (normalCode == ExitSuccess && null (actionLines normalOut))
  (expectCode, _, _) <- readProcessWithExitCode binary ["expect", cliDecoded, "session", "idle", cliExpected] ""
  check "expect generates a baseline from the corrected decoder output" (expectCode == ExitSuccess)
  let expectedOpts = ["--expected", cliExpected, "--stop", "idle"]
  (expectedCode, _, _) <- cliDecode expectedOpts [normal]
  check "the baseline admits the normal capture with expected checks enabled" (expectedCode == ExitSuccess)
  forM_ [0, 1 :: Int] $ \core -> do
    storage <- source ("cli-storage-core-" ++ show core) header [(0, storageOnly core, const True)]
    cliDecode [] [storage] >>= stoppedNow "an issuer flag without a ring entry is an immediate stop" ("STORAGE UNTRUSTED on core " ++ show core)
  mixed <- source "cli-storage-and-heap" header [(0, withHeap 0xa03000 (storageOnly 0), const True)]
  cliDecode expectedOpts [mixed] >>= stoppedNow "storage failure takes precedence over an expected heap mismatch" "STORAGE UNTRUSTED"
  cliDecode ["--expected", scratch </> "missing.json", "--stop", "idle"] [mixed]
    >>= stoppedNow "missing expectations cannot hide an observed immediate stop" "STORAGE UNTRUSTED"
  partial <- source "cli-lens-incomplete" header [(0, content emulatorTrace, (\w -> windowRole w /= LensCom "transfer"))]
  forM_ [([2, 1, 0, 0], [0, 0, 0], "2/1/0/0"), ([1, 2, 0, 0], [0, 0, 0], "1/2/0/0"),
         ([1, 0, 0, 0], [0, 0, 1], "transfer queue 0/0/1"), ([1, 0, 0, 0], [1, 1, 0], "transfer queue 1/1/0")] $ \(states, queue, fact) -> do
    let bytes = withLens [(LensCom "state", states), (LensCom "transfer", queue)] refusedOnly
    sample <- source ("cli-lens-" ++ show (states, queue)) header [(0, bytes, const True)]
    cliDecode [] [normal, sample, partial] >>= stoppedNow "a non-baseline lens state survives a later missing read" fact
    report <- either fail pure . eitherDecodeStrict' =<< B.readFile cliDecoded
    let stops = array (field "stops" (field "lens_communication" report))
    check "each stop exposes only its own transfer queue" (map (field "transfer_queue") stops == [toJSON [0, 0, 0 :: Word32], toJSON queue, Null])
  refused <- source "cli-lens-refusal" header [(0, refusedOnly, const True)]
  (refusedCode, refusedOut, _) <- cliDecode [] [refused]
  check "a refusal alone follows the unexpected stop rule without authorizing another read"
    (refusedCode == ExitFailure 3 && not ("full plan" `isInfixOf` refusedOut)
      && case actionLines refusedOut of [l] -> "OPERATOR: UNEXPECTED" `isPrefixOf` l; _ -> False)
  let exceptionOnly w
        | windowRole w == Exceptions = B.take 0x80 (content bodyTrace w) <> B.drop 0x80 (content emulatorTrace w)
        | otherwise = content emulatorTrace w
  fault <- source "cli-fault" header [(0, exceptionOnly, const True)]
  cliDecode expectedOpts [fault, normal] >>= stoppedNow "a recorded CPU exception never offers a full read" "CPU EXCEPTION"

  -- Root's live-view start refused by the lens policy: a PeerRefused record in core 0's refusal
  -- slot 6 (site 0x0201, DirectDrive), with and without core 0's first-idle milestone.
  let lensText = String "C1 saw a lens: it refused the live-view start, live view never started and Root never reached first idle; a dark shooting screen is expected; the session ends by battery removal after one read."
      refusedTrace word0 = foldr (\(at, v) t -> setWord at v t) bodyTrace
        [(slot6, 0x300), (slot6 + 4, 0x0201 + 4 * 0x10000 + 43 * 0x1000000), (slot6 + 8, word0), (slot6 + 12, 1), (0xbc, 7), (0x68f0, 7)]
      idle t = setWord 0x94 (wordAt 0x94 t + 0x10) t
      lensSeenIn d = (field "set" (field "lens_seen" (json d)), lensText `elem` array (field "alerts" (json d)))
  imgDc <- decodeBytes "lens-seen-imgdc" (contentWith 0x1500 (refusedTrace 0x2b2f3f13)) (const True)
  lensDc <- decodeBytes "lens-seen-lensdc" (contentWith 0x1500 (refusedTrace 0xff324202)) (const True)
  reachedIdle <- decodeBytes "lens-seen-idle" (contentWith 0x1500 (idle (refusedTrace 0x2b2f3f13))) (const True)
  otherRefusal <- decodeBytes "lens-seen-other" (contentWith 0x1500 (refusedTrace 0x2b2f3f16)) (const True)
  check "a refused live-view start without core 0's first idle says C1 saw a lens, as an alert"
    (lensSeenIn imgDc == (Bool True, True) && lensSeenIn lensDc == (Bool True, True)
      && length (array (field "live_view_refusals" (field "lens_seen" (json imgDc)))) == 1)
  let afterText = String "C1 saw a lens after start-up: it refused a live-view start at clock 768, live view stopped; a dark shooting screen is expected; the session ends by battery removal after one read."
  check "a refused live-view start after core 0's first idle says C1 saw a lens after start-up, with the refusal's clock"
    (field "set" (field "lens_seen" (json reachedIdle)) == Bool True
      && afterText `elem` array (field "alerts" (json reachedIdle)) && not (lensText `elem` array (field "alerts" (json reachedIdle)))
      && field "core0_first_idle" (field "lens_seen" (json reachedIdle)) == Bool True
      && field "first_refusal_clock" (field "lens_seen" (json reachedIdle)) == Number 768)
  check "no lens alert without those refusals or with another refusal"
    (lensSeenIn body == (Bool False, False) && lensSeenIn otherRefusal == (Bool False, False)
      && not (any (`elem` array (field "alerts" (json otherRefusal))) [afterText, lensText]))
  let exceptionCores j = array (field "cores" (field "exceptions" j))
      firstOn j core = field "first" (exceptionCores j !! core)
  check "core 1's first data abort decodes with its fault and the count of both, and raises an alert"
    (map (`field` firstOn bj 1) ["type", "fault_status", "write", "far", "interrupted_mode", "exception_mode", "lr_sp_are"]
        == [String "data-abort", String "permission", Bool True, String "0x00000010", String "svc", String "abort", String "the interrupted mode's"]
      && field "address" (field "pc" (firstOn bj 1)) == String "0x00acd000"
      && map (`field` (exceptionCores bj !! 1)) ["installed", "count", "recorded"] == [Bool True, Number 2, Bool True]
      && field "first" (exceptionCores bj !! 0) == Null
      && any (\a -> a == String "CPU EXCEPTION on core 1: data-abort at pc 0x00acd000 (2 in all)") (array (field "alerts" bj))
      && length [() | e <- decodedEvents body, eventKind e == "exception", eventCore e == 1] == 2)
  check "an installed hook without an exception reports none"
    (all (\c -> field "installed" c == Bool True && field "recorded" c == Bool False) (exceptionCores (json emulator))
      && field "address" (field "stock_hook" (exceptionCores (json emulator) !! 0)) == String "0x0069cc6c")
  let stacks j = array (field "stacks" (field "stack_marks" j))
      usedOf j = map (field "used_bytes") (stacks j)
  check "the marks decode per stack, and only the body's handler use over 3,072 B raises the UNEXPECTED alert"
    (usedOf bj == map Number [3200, 0, 0x900, 0x180] && usedOf (json emulator) == map Number [1000, 0, 0, 0]
      && map (field "painted") (stacks bj) == [Bool True, Bool False, Bool True, Bool True]
      && decodedDecision body == StopNow
      && any (\a -> "core 0's handler mark 3200 B, above 3072 B and below the 4096 B area: deeper than any run, inside the analysed bound" `isInfixOf` show a) (array (field "alerts" bj))
      && null (array (field "alerts" (json emulator))))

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

  -- A keep-first slot at or above the committed count the header read is not taken on that pass.
  let lastCore0 = length [() | e <- decodedEvents emulator, eventCore e == 0] - 1
      headBehind w = if windowRole w == TraceHead then content (behind emulatorTrace) w else content emulatorTrace w
      core0 d = [(eventIndex e, eventTrusted e) | e <- decodedEvents d, eventCore e == 0]
  unconfirmed <- source "unconfirmed" full [(0, headBehind, const True)]
  confirmed <- source "confirmed" full [(0, headBehind, const True), (1, content emulatorTrace, const True)]
  check "a slot above the committed count is reported unconfirmed"
    (fmap (lookup (toInteger lastCore0) . core0) (decodeWith [unconfirmed]) == Right (Just False))
  check "the next pass confirms it once its header covers it"
    (fmap (lookup (toInteger lastCore0) . core0) (decodeWith [confirmed]) == Right (Just True))

  -- Past both rings: keep-first holds the first 384, wrapping the newest that the read can trust.
  overflow <- decodeIn "overflow" overflowTrace (const True)
  let wrapping = [(eventIndex e, fst (eventWords e)) | e <- decodedEvents overflow, eventRing e == "wrapping"]
      kept = [fst (eventWords e) | e <- decodedEvents overflow, eventCore e == 1, eventRing e == "keep-first"]
  check "keep-first keeps the initialisation record and the first 383 records" (kept == 0 : [0 .. 382])
  check "the wrapping ring keeps the newest records the read can trust" (wrapping == [(i, 383 + fromIntegral i) | i <- [46 .. 300]])
  check "the gap counts the wrapping records lost" ([(gapCore g, gapKeepFull g, gapWrappingLost g) | g <- decodedGaps overflow, gapCore g == 1] == [(1, True, 46)])

  -- Two attaches of one boot: the first stops a few windows into core 0's keep-first ring, the
  -- second reads the resume plan from there.
  let cut = firstOf (KeepFirst 0) + 4
  resumeAtCut <- either fail pure (resumePlan cut full)
  first <- source "attach-1" full [(0, content overflowTrace, (< cut) . windowIndex)]
  second <- source "attach-2" resumeAtCut [(0, content overflowTrace, const True)]
  let strip d = [(eventCore e, eventRing e, eventIndex e, eventWords e, eventTrusted e) | e <- decodedEvents d]
  case decodeWith [first, second] of
    Left e -> check ("two attaches of one boot merge: " ++ e) False
    Right mergedDecode -> do
      check "two attaches of one boot merge into the whole capture's records"
        (null (decodedMissing mergedDecode) && strip mergedDecode == strip overflow)
      check "each window names the latest capture that read it"
        (M.toList (decodedSources mergedDecode) == [(i, if i < cut && i `notElem` [windowIndex w | w <- resumeAtCut] then 0 else 1) | i <- [0 .. length full - 1]])
      check "the merge states what tied the captures to one boot"
        (any (("initialisation record" `isInfixOf`) . show) (array (field "same_boot" (json mergedDecode))))
  otherBoot <- source "attach-other-boot" resumeAtCut [(0, content emulatorTrace, const True)]
  check "captures of different boots are refused"
    (either ("different images or boots" `isInfixOf`) (const False) (decodeWith [first, otherBoot]))
  headless <- source "attach-headless" resumeAtCut [(0, content overflowTrace, (/= TraceHead) . windowRole)]
  check "a capture without the trace header cannot be merged"
    (either ("cannot be tied" `isInfixOf`) (const False) (decodeWith [first, headless]))

  -- Two stops of one boot, the second with core 0's counter 5 raised from 3 to 7.
  let raised = setWord (0x140 + 0x2800 + 4 * 5) 7 emulatorTrace
  stop1 <- source "stop-1" full [(0, content emulatorTrace, const True)]
  stop2 <- source "stop-2" full [(0, content raised, const True)]
  case decodeWith [stop1, stop2] of
    Left e -> check ("two stops of one boot decode: " ++ e) False
    Right stops -> do
      let sj = json stops
          counterIn s = [field "value" c | c <- array (field "counters" s), field "core" c == Number 0, field "index" c == Number 5]
      check "each stop decodes its own counters, status, exception records and stack marks"
        (map counterIn (array (field "stops" sj)) == [[Number 3], [Number 7]]
          && all (\s -> field "status" s /= Null && field "exceptions" s /= Null && field "stack_marks" s /= Null) (array (field "stops" sj)))
      check "a stop reports its counters' change since the stop before"
        ([map (`field` d) ["core", "index", "previous", "value", "delta"] | s <- drop 1 (array (field "stops" sj)), d <- array (field "counter_deltas" s)]
           == [map Number [0, 5, 3, 7, 4]]
          && all (null . array . field "counter_deltas") (take 1 (array (field "stops" sj))))
      check "the merged counter is the latest stop's, and every window names that stop"
        ([counterValue c | c <- decodedCounters stops, counterCore c == 0, counterIndex c == 5] == [7]
          && [field "stop" w | w <- array (field "window_sources" sj)] == [toJSON (scratch </> "stop-2")])
      check "an untouched task 1 stack low end is no event"
        (decodedDecision stops == Continue && field "touched" (field "task1_stack_low" sj) == Bool False
          && field "form" (field "task1_stack_low" sj) == String "baseline")

  -- Task 1's stack low end: baseline form (first stop not filled, a later stop changed two words)
  -- and fill form (the first stop's lowest words hold a fill, the top 56 words differ).
  let stackChanged = stackWith 250 251 0xdeadbeef staleStack
      stackOf d = field "task1_stack_low" (json d)
      stackAlerts d = [a | String a <- array (field "alerts" (json d)), "task 1's stack low end" `isInfixOf` show a]
  base1 <- source "stack-base-1" full [(0, content emulatorTrace, const True)]
  base2 <- source "stack-base-2" resume [(0, withStack stackChanged (content emulatorTrace), const True)]
  case decodeWith [base1, base2] of
    Left e -> check ("two stops with a changed stack decode: " ++ e) False
    Right d -> check "a word changed since the first stop is an UNEXPECTED touch, with its lowest address and the range"
      (decodedDecision d == Unexpected && field "form" (stackOf d) == String "baseline" && field "baseline_stop" (stackOf d) == Number 0
        && [field "lowest_touched" s | s <- array (field "stops" (stackOf d))] == [Null, String "0x00a4b5e8"]
        && map show (stackAlerts d) == [show ("UNEXPECTED at stop 1 (" ++ (scratch </> "stack-base-2") ++ "): task 1's stack low end [0x00a4b200, 0x00a4b600) touched over [0x00a4b5e8, 0x00a4b5f0), lowest touched address 0x00a4b5e8, 2 word(s) changed since the first stop")])
  let filled word = B.concat (replicate 256 (le32 word))
      absentStack = stackWith 240 255 0x1234 (filled 0xd5d5d5d5)
  filledClean <- decodeBytes "stack-fill-clean" (withStack (filled 0x01010101) (content emulatorTrace)) (const True)
  filledTouched <- decodeBytes "stack-fill-touched" (withStack (stackWith 200 255 0x1234 (filled 0x01010101)) (content emulatorTrace)) (const True)
  absentOnly <- decodeBytes "stack-fill-absent" (withStack absentStack (content emulatorTrace)) (const True)
  check "the lowest words still 0x01 with the upper part altered is a touch, UNEXPECTED with its address"
    (decodedDecision filledClean == Continue && field "form" (stackOf filledClean) == String "fill" && null (stackAlerts filledClean)
      && decodedDecision filledTouched == Unexpected && field "form" (stackOf filledTouched) == String "fill"
      && field "fill_word" (stackOf filledTouched) == String "0x01010101" && field "fill_absent" (stackOf filledTouched) == Bool False
      && [field "lowest_touched" s | s <- array (field "stops" (stackOf filledTouched))] == [String "0x00a4b520"]
      && length (stackAlerts filledTouched) == 1)
  check "a window without 0x01 in its lowest words at the first stop is reported as fill absent, never UNEXPECTED"
    (decodedDecision absentOnly == Continue && null (stackAlerts absentOnly)
      && field "form" (stackOf absentOnly) == String "baseline" && field "fill_absent" (stackOf absentOnly) == Bool True
      && field "first_stop_lowest_word" (stackOf absentOnly) == String "0xd5d5d5d5"
      && field "note" (stackOf absentOnly) /= Null && field "touched" (stackOf absentOnly) == Bool False)
  absent1 <- source "stack-absent-1" full [(0, withStack absentStack (content emulatorTrace), const True)]
  absent2 <- source "stack-absent-2" resume [(0, withStack (stackWith 100 100 0x5678 absentStack) (content emulatorTrace), const True)]
  check "with the fill absent, a later change from the first stop is the touch"
    (either (const False) (\d -> decodedDecision d == Unexpected && field "fill_absent" (stackOf d) == Bool True
        && [field "lowest_touched" s | s <- array (field "stops" (stackOf d))] == [Null, String "0x00a4b390"])
      (decodeWith [absent1, absent2]))

  -- Compare, through the decoded JSON documents.
  let roundTrip d = either error id (eitherDecodeStrict' (L.toStrict (encode (json d)))) :: Run
      result = compareRuns (roundTrip emulator) (roundTrip body)
      strings v = [s | String s <- array v]
  check "the body used 0x72b110, kernel entry 9, a timeout and a storage refusal that the emulator did not"
    (all (`elem` strings (field "used_only_by_body" result)) ["retained 0x0072b110", "counter service-body 9", "completion op=7", "storage-untrusted"])
  check "compare flags storage untrusted on the body only"
    (field "body" (field "storage_untrusted" result) == Bool True && field "emulator" (field "storage_untrusted" result) == Bool False
      && field "flag" (field "storage_untrusted" result) /= Null)
  check "the emulator used the kernel post the body did not" (strings (field "used_only_by_emulator" result) == ["kernel-post queue=50 op=0x0110"])
  check "the post's result differs"
    (any (\r -> field "interface" r == String "peer queue=50 op=0x0110" && field "body" r == Array (V.fromList [String "NoBlock"])) (array (field "results" result)))
  check "core 0's order differs and core 1's does not" (map (field "core") (array (field "order" result)) == [Number 0])
  check "0xf01bc8 never completed on the body only"
    ([field "status" i | i <- array (field "body" (field "never_completed" result)), field "interface" i == String "retained 0x00f01bc8"] == [String "open"]
      && null (array (field "emulator" (field "never_completed" result)))
      && all (`elem` strings (field "incomplete_only_on_body" result)) ["retained 0x00f01bc8", "completion op=7"])
  check "the boot stages compare body against emulator"
    ([(field "half" r, field "stage" r, field "body_minus_emulator" r) | r <- array (field "boot_stages" result)] ==
      [(Number 0, String "0x00000100", Number 0), (Number 0, String "0x00000200", Number 0), (Number 1, String "0x00000000", Number 0x80)])
  check "the census compares body against emulator across the saclac and modal sets"
    ([[field "entry" r, field "set" r, field "table" r, field "index" r, field "word" r] | r <- array (field "only_body" (field "census" result))]
        == [ [Number 900, String "saclac-second", Number 6, Number 1, String "0x00f20034"]
           , [Number 3728, String "modal-action", Number 74, Number 500, String "0x00e31cdc"] ]
      && map (field "entry") (array (field "only_emulator" (field "census" result))) == [Number 100, Number 964])
  check "modal controllers 0 and 74, which stock dispatches in reaction to reads, are marked expected during reads, with a note"
    (map (field "expected_during_reads") (array (field "only_body" (field "census" result))) == [Bool False, Bool True]
      && map (field "expected_during_reads") (array (field "only_emulator" (field "census" result))) == [Bool False, Bool True]
      && field "note" (field "census" result) /= Null && field "census_note" ej /= Null)

  count <- readIORef failures
  when (count > 0) exitFailure
  putStrLn "trace tool tests passed"
