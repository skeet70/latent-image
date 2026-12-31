-- | Decodes the witness lamp channel (`replacement/witness/src/channel.rs`) from timed lamp levels: video frames or
-- the store times of a device-store log. Each frame is clocked on its own, from its sync and data runs, so frames at
-- different half-bit lengths (W0) decode in one pass; a frame cut short yields the words that arrived whole. The
-- tick length comes from W0's frames, so no tick length is assumed.
module Replacement.Witness.Decode
  ( Sample (..)
  , Run (..)
  , Decoded (..)
  , Frame (..)
  , Kind (..)
  , FaultCode (..)
  , faultCode
  , trappedAt
  , SoftwareFault (..)
  , softwareFault
  , waitFields
  , statusFields
  , Reading (..)
  , defaultReading
  , videoRuns
  , decodeVideo
  , storeRuns
  , framesOf
  , calibrationWord
  , calibrationHalfBits
  , calibrationOf
  , streamUnit
  , onStream
  , tickOf
  , storeLevel
  , levelsOfStores
  , parseSamples
  ) where

import Data.Bits (clearBit, popCount, shiftL, shiftR, testBit, (.&.), (.|.))
import Data.Function (on)
import Data.List (intercalate, minimumBy, sort, sortOn)
import qualified Data.List.NonEmpty as NE
import Data.Maybe (fromMaybe, listToMaybe)
import Data.Ord (comparing)
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.Witness.LockHolder (holderText, lockHolder)
import Replacement.Witness.StartStatus (startOf, startRequests)

-- | One video frame: its timestamp in seconds (the start of its exposure, up to a constant) and the fraction of its
-- exposure the lamp was lit, 0 to 1.
data Sample = Sample {sampleTime :: !Double, sampleLevel :: !Double} deriving (Eq, Show)

-- | A run of one level: start and length in seconds. `runOpen` marks the first and last run, whose true extent the
-- samples do not bound.
data Run = Run {runLit :: !Bool, runStart :: !Double, runLength :: !Double, runOpen :: !Bool} deriving (Eq, Show)

-- | A word and whether its parity bit matched.
data Decoded = Decoded {decodedValue :: !Word32, decodedParity :: !Bool} deriving (Eq, Show)

data Kind = Status | Fault | Nested | Waiting | HelperCheck | Calibration deriving (Eq, Show)

-- | A frame's sync time, half-bit length in seconds, whole words, and whether it ended before a sync.
data Frame = Frame {frameTime :: !Double, frameUnit :: !Double, frameWords :: ![Decoded], frameCut :: !Bool, frameKind :: !Kind}
  deriving (Eq, Show)

-- | How video is read: the exposure in seconds (`Nothing`: estimated from the share of transitions that land in a
-- partly lit frame), and whether timestamps are refit to a steady frame clock (a camera with dynamic framerate off).
data Reading = Reading {readingExposure :: !(Maybe Double), readingRefit :: !Bool} deriving (Eq, Show)

defaultReading :: Reading
defaultReading = Reading Nothing True

calibrationWord :: Word32
calibrationWord = 0xa55ac33c

-- | `CALIBRATION_HALF_BITS`: W0 sends its frames back to back at these half-bit lengths in ticks, in this order.
calibrationHalfBits :: [Int]
calibrationHalfBits = [5, 6, 8, 10]

-- | Half-bits in a one-word frame (`channel::slots(1)`) and in its lit and dark sync.
oneWordSlots, syncLit :: Int
oneWordSlots = 72
syncLit = 3

-- | Levels below this share of the exposure, or above one minus it, count as wholly dark or lit.
partial :: Double
partial = 0.02

lit :: Sample -> Bool
lit s = sampleLevel s >= 0.5

-- | Runs of equal level in video. Each edge is placed from a partly lit frame on either side, the share of its
-- exposure in the new level giving the edge's time within it, or midway between the exposures around it.
videoRuns :: Reading -> [Sample] -> [Run]
videoRuns reading samples = case NE.nonEmpty (NE.groupBy ((==) `on` lit) timed) of
  Nothing -> []
  Just groups ->
    let gs = NE.toList groups
        starts = sampleTime (NE.head (NE.head groups)) : zipWith (\a b -> edgeTime exposure (NE.last a) (NE.head b)) gs (drop 1 gs)
        end = sampleTime (NE.last (NE.last groups)) + exposure
     in runsFrom (zip (map (lit . NE.head) gs) starts) end
  where
    timed = if readingRefit reading then refit samples else samples
    exposure = fromMaybe (estimateExposure timed) (readingExposure reading)

-- | The time of the edge between frame `a` and the next frame `b` of the other level.
edgeTime :: Double -> Sample -> Sample -> Double
edgeTime exposure a b = case [sampleTime f + exposure * (1 - toward f) | (f, inside) <- [(a, toward a > partial), (b, toward b < 1 - partial)], inside] of
  [] -> (sampleTime a + exposure + sampleTime b) / 2
  ts -> sum ts / fromIntegral (length ts)
  where
    toward f = if lit b then sampleLevel f else 1 - sampleLevel f

-- | The frame period times the share of transitions with a partly lit frame beside them.
estimateExposure :: [Sample] -> Double
estimateExposure samples = if null pairs then period else period * fromIntegral (length (filter inside pairs)) / fromIntegral (length pairs)
  where
    period = framePeriod (map sampleTime samples)
    pairs = [(a, b) | (a, b) <- zip samples (drop 1 samples), lit a /= lit b]
    inside (a, b) = any (\l -> l > partial && l < 1 - partial) [sampleLevel a, sampleLevel b]

framePeriod :: [Double] -> Double
framePeriod ts = case sort (zipWith (-) (drop 1 ts) ts) of
  [] -> 0
  ds -> ds !! (length ds `div` 2)

-- | Timestamps replaced by a least-squares line over frame indices; a gap of about n periods advances the index by n,
-- so dropped frames keep their place.
refit :: [Sample] -> [Sample]
refit samples
  | length ts < 3 || period <= 0 = samples
  | otherwise = zipWith (\s n -> s {sampleTime = intercept + slope * n}) samples ns
  where
    ts = map sampleTime samples
    period = framePeriod ts
    ns = map fromIntegral (scanl (\n d -> n + max 1 (round (d / period))) (0 :: Int) (zipWith (-) (drop 1 ts) ts)) :: [Double]
    count = fromIntegral (length ts)
    meanN = sum ns / count
    meanT = sum ts / count
    slope = sum (zipWith (\n t -> (n - meanN) * (t - meanT)) ns ts) / sum [(n - meanN) ^ (2 :: Int) | n <- ns]
    intercept = meanT - slope * meanN

-- | Runs of a store log: each level holds from the store that set it until the next store that changed it.
storeRuns :: [(Double, Word32)] -> [Run]
storeRuns stores = case reverse levels of
  [] -> []
  (end, _) : _ -> runsFrom changes end
  where
    levels = levelsOfStores stores
    changes = [(l, t) | ((t, l), before) <- zip levels (Nothing : map (Just . snd) levels), Just l /= before]

-- | Runs from each run's level and start, and the end of the last; the first and last are open.
runsFrom :: [(Bool, Double)] -> Double -> [Run]
runsFrom starts end = zipWith3 run [0 :: Int ..] starts (drop 1 (map snd starts) ++ [end])
  where
    final = length starts - 1
    run index (l, start) stop = Run l start (stop - start) (index == 0 || index == final)

-- | Whether a run of `x` half-bits is data: Manchester only has to tell one half-bit from two, so a data run is any
-- run from 0.4 up to 2.5 half-bits, one below 1.5 and two above.
onGrid :: Double -> Bool
onGrid x = x >= 0.4 && x < 2.5

halfBits :: Double -> Int
halfBits x = if x < 1.5 then 1 else 2

-- | Every frame: a lit run of at least three half-bits and a dark one of three or four, then data runs of one or
-- two half-bits until a run that fits neither.
framesOf :: [Run] -> [Frame]
framesOf (lit' : dark : rest)
  | runLit lit' && not (runLit dark) && not (runOpen dark), Just (frame, remaining) <- frameAt lit' dark rest = frame : framesOf remaining
framesOf (_ : rest) = framesOf rest
framesOf [] = []

frameAt :: Run -> Run -> [Run] -> Maybe (Frame, [Run])
frameAt litRun dark rest = do
  let probe = map runLength (take 24 (takeWhile (not . runOpen) rest))
      fromSync = [runLength dark / 3, runLength dark / 4] ++ [(runLength litRun + runLength dark) / k | not (runOpen litRun), k <- [6, 7, 8]]
      -- The probe's median run is one or two half-bits.
      median = sort probe !! (length probe `div` 2)
      fromProbe = [median, median / 2]
      misfit u = sum [min 1 (distance (x / u)) ^ (2 :: Int) | x <- probe] / fromIntegral (max 1 (length probe))
      distance x = min (abs (x - 1)) (abs (x - 2))
  guard' (length probe >= 4)
  let first = minimumBy (comparing misfit) (fromSync ++ fromProbe)
  guard' (misfit first < 0.05)
  let (body, after) = span (\r -> not (runOpen r) && onGrid (runLength r / first)) rest
      counts = [halfBits (runLength r / first) | r <- body]
      unit = sum (map runLength body) / fromIntegral (max 1 (sum counts))
      darkUnits = round (runLength dark / unit) :: Int
      litOk = runOpen litRun || runLength litRun / unit >= 2.5
  guard' (litOk && darkUnits >= 3 && darkUnits <= 4)
  let slots = replicate (darkUnits - 3) False ++ concat (zipWith replicate counts (map runLit body))
      (closing, endsInSync) = case after of
        next : _ | not (runOpen next) && runLength next / unit >= 2.5 -> ([runLit next], runLit next)
        next : _ | runOpen next -> ([runLit next], False)
        _ -> ([], False)
      choose = listToMaybe [s | extra <- [closing, []], let s = slots ++ extra, length s `mod` 66 == 0]
      chosen = fromMaybe slots choose
      (bits, broken) = pairs chosen
      decoded = map decodeWord (chunks bits)
      cut = broken || not endsInSync || length bits `mod` 33 /= 0
  guard' (not (null decoded))
  pure (Frame (runStart dark) unit decoded cut (kindOf decoded), after)
  where
    guard' ok = if ok then Just () else Nothing
    pairs (True : False : more) = let (bs, broken) = pairs more in (True : bs, broken)
    pairs (False : True : more) = let (bs, broken) = pairs more in (False : bs, broken)
    pairs [] = ([], False)
    pairs [_] = ([], False)
    pairs _ = ([], True)
    chunks bs = if length bs < 33 then [] else take 33 bs : chunks (drop 33 bs)
    decodeWord bs =
      let value = foldl (\acc bit -> acc `shiftL` 1 .|. (if bit then 1 else 0)) 0 (take 32 bs) :: Word32
          parity = drop 32 bs == [odd (popCount value)]
       in Decoded value parity

-- | A fault frame's code word (`page::code`): task id (0 for none), exception type, core, nested, and for an owned
-- panic its unit and line (0 and 0 otherwise). A task id is at most 120, so bit 7 is the unit's sixth bit, except in a
-- bounded wait, whose tag takes the whole byte. A unit on the second page (`xm1_witness_panic::SECOND_PAGE`) reads with its
-- line rounded down to a multiple of four, at most 1,020.
data FaultCode = FaultCode {codeTask :: !Word32, codeClass :: !Word32, codeCore :: !Word32, codeNested :: !Bool, codeUnit :: !Word32, codeLine :: !Word32}
  deriving (Eq, Show)

faultCode :: Word32 -> FaultCode
faultCode w
  | class' == boundedWait = code (w .&. 0xff) low
  | class' == 2 && unit == 0x3f = (code (w .&. 0x7f) (0x40 + line `shiftR` 8)) {codeLine = 4 * (line .&. 0xff)}
  | otherwise = code (w .&. 0x7f) unit
  where
    class' = w `shiftR` 8 .&. 7
    low = w `shiftR` 14 .&. 0x1f
    unit = low .|. (w .&. 0x80) `shiftR` 2
    line = w `shiftR` 19
    code task unit' = FaultCode task class' (if testBit w 12 then 1 else 0) (testBit w 13) unit' line

-- | A fault frame's second word for an exception class: the instruction that trapped, and whether it is Thumb. An svc
-- saves the address after itself; the undefined entry takes 4 from the link register in either state.
trappedAt :: Word32 -> Word32 -> (Word32, Bool)
trappedAt exception word = (case exception of
  1 | thumb -> pc + 2
  2 -> pc - (if thumb then 2 else 4)
  _ -> pc, thumb)
  where
    thumb = testBit word 0
    pc = clearBit word 0

-- | What domain B's exception record holds with class 5, the vector at 0x14 that ARMv7-R does not take: Root's core-1 tick stub, or Root's panic
-- handler in a task, which records the address after the call that panicked (`replacement/saclac/root_image`).
data SoftwareFault = Core1Thumb Word32 | RootPanic Word32 deriving (Eq, Show)

softwareFault :: FaultCode -> Word32 -> Maybe SoftwareFault
softwareFault code word
  | codeClass code /= 5 || codeCore code /= 1 = Nothing
  | testBit word 0 = Just (Core1Thumb (clearBit word 0))
  | otherwise = Just (RootPanic word)

-- | A fault frame's code word has bit 11 set (`page::code::MARKER`), bit 13 for a nested entry; a status word's
-- lamp code leaves bit 11 clear. The bounded wait's code word and the runtime-helper check's have classes no exception has.
kindOf :: [Decoded] -> Kind
kindOf [Decoded w _] | w == calibrationWord = Calibration
kindOf (Decoded first _ : _)
  | testBit first 11 = case codeClass (faultCode first) of
      0 -> HelperCheck
      class' | class' == boundedWait -> Waiting
      _ | testBit first 13 -> Nested
      _ -> Fault
kindOf _ = Status

-- | `page::code::BOUNDED_WAIT`.
boundedWait :: Word32
boundedWait = 6

-- | A pc whose bit 0 marks Thumb state.
statePc :: Word32 -> String
statePc w = hex (clearBit w 0) ++ (if testBit w 0 then " Thumb" else "")

-- | `core1::Site`: the waits core 1 reports, as units of a bounded wait's frame.
core1Sites :: [(Word32, String)]
core1Sites = [(core1Vector, "core 1's IRQ vector"), (0x17, "core 1's lock acquire"), (core0InB, "core 0 in domain B's lock acquire"), (core0Fault, "core 0 stopped after its fault")]

core1Vector, core0InB, core0Fault :: Word32
core1Vector = 0x16
core0InB = 0x19
core0Fault = 0x1a

-- | The words of a frame a bounded wait in loader B sends (`core1::frame`). Core 0's tick stood still for the whole wait.
core1WaitFields :: [Word32] -> [(String, String)]
core1WaitFields [] = []
core1WaitFields (first : rest) =
  [("site", fromMaybe "" (lookup (codeUnit code) core1Sites)), (if onCore0 then "running" else "running_b", show (codeLine code))]
    ++ [("tag", hex (codeTask code)) | codeUnit code `elem` [core1Vector, core0Fault]]
    ++ take 1 [("status", hex word) | word <- rest]
    ++ [("core_1_regions", "changed") | word <- take 1 rest, not onCore0, testBit word 7]
    ++ zip (map (other ++) ["_exception", "_pc"] ++ ["lock_word", "waiter"]) (zipWith ($) [show, trappedText (fromMaybe 0 (listToMaybe (drop 1 rest))), hex, hex] (drop 1 rest))
  where
    code = faultCode first
    onCore0 = codeUnit code == core0InB
    other = if onCore0 then "core_1" else "core_0"

-- | `watch::UNIT`.
core1Stopped :: Word32
core1Stopped = 0x18

-- | The words of the frame core 0 sends while core 1's ticks have stopped (`watch::snapshot`).
stoppedFields :: [Word32] -> [(String, String)]
stoppedFields [] = []
stoppedFields (first : rest) =
  [("site", "core 1 stopped"), ("running_b", show (codeLine code)), ("global_lock", hex (codeTask code))]
    ++ zip ["core_1_last_pc", "core_1_waits_for", "core_1_waiter", "core_1_last_tick"] (zipWith ($) [statePc, waits, hex, show] rest)
  where
    code = faultCode first
    waits word = if word == 0 then "nothing recorded" else hex word

-- | The trapped instruction (`trappedAt`) of a record's class and saved pc.
trappedText :: Word32 -> Word32 -> String
trappedText exception word = case trappedAt exception word of
  (at, thumb) -> hex at ++ (if thumb then " Thumb" else "")

-- | The words of a bounded wait's frame (`spin::frame`) that arrived, by name.
waitFields :: [Word32] -> [(String, String)]
waitFields [] = []
waitFields (first : rest)
  | codeUnit (faultCode first) `elem` map fst core1Sites = core1WaitFields (first : rest)
  | codeUnit (faultCode first) == switchOff = switchOffFields (faultCode first) rest
  | codeUnit (faultCode first) == core1Stopped = stoppedFields (first : rest)
  | otherwise =
      [ ("site", site)
      , ("running", show (codeLine code .&. 0x7f))
      , ("holder", if codeCore code == 1 then "core 1" else "core 0")
      ]
        ++ [("tag", hex (codeTask code)) | codeUnit code /= schedulerAcquire]
        ++ [("core_1_interrupt", reached ++ ", depth " ++ show depth) | codeCore code == 1, Just reached <- [lookup (stage .&. 7) stages], let depth = stage `shiftR` 3]
        ++ zip names (zipWith ($) shows' rest)
  where
    code = faultCode first
    schedulerAcquire = 0x15
    -- `page::code::STAGE_SHIFT`: the last `vector_progress::Stage` core 1's owned vector reached.
    stage = codeLine code `shiftR` 7
    stages = [(1, "entered"), (2, "lock claimed"), (3, "handler returned"), (4, "exit reached")]
    site = case codeUnit code of
      0x13 -> "IRQ vector"
      0x14 -> "critical pair"
      0x15 -> "scheduler acquire"
      other -> hex other
    lock = holderText . lockHolder
    (names, shows')
      | codeCore code == 1 = (["core_1_w2", "record_class", "record_pc", "scheduler_lock_b", "object_lock_b"], [entry, show, recordPc, lock, lock])
      | otherwise = (["holder_site", "waiter_site", "scheduler_lock_b", "object_lock_b"], [lock, lock, lock, lock])
    recordPc = trappedText (fromMaybe 0 (listToMaybe (drop 1 rest)))
    entry word = "class " ++ show (word `shiftR` 16) ++ " count " ++ show (word .&. 0xffff)

-- | `off::UNIT`.
switchOff :: Word32
switchOff = 0x1d

-- | The words of a switched-off camera's frame (`off::blink`) that arrived, by name.
switchOffFields :: FaultCode -> [Word32] -> [(String, String)]
switchOffFields code rest =
  [("site", "switch-off"), ("by", "core " ++ show (codeCore code)), ("armed", named classes (codeTask code))]
    ++ concat (zipWith ($) [cause, \word -> [("detail", hex word)], \word -> [("power_hold", if testBit word 0 then "held" else "released")]] rest)
  where
    classes = ["shutter", "lens", "charger", "cleaning", "motor reset"]
    steps = ["", "outputs", "ports", "hold", "pulse timers", "cleaning", "wait", "outputs again", "ports again", "hold again", "drive low"]
    cause word =
      [ ("cause", fromMaybe (hex (word .&. 0xff)) (lookup (word .&. 0xff) causes))
      ] ++ progress word
    progress word
      | word .&. 0xff /= 7 = [("faulted_steps", named steps (word `shiftR` 8))]
      | otherwise = [("backup_calls_since_begun", if testBit word 17 then show (word `shiftR` 8 .&. 0xff) else "no switch-off seen"), ("backup_call_refused", if testBit word 16 then "yes" else "no"), ("hold_read_1_in_this_boot", if testBit word 18 then "yes" else "no, so power_hold says nothing about a release"), ("motor_reset_ended_by_time", if testBit word 19 then "yes" else "no"), ("parts_answered_of_0x1ff", if testBit word 17 then hex (word `shiftR` 20 .&. 0x1ff) else "no switch-off seen")]
    causes = zip [1 ..] ["fault", "deadline", "motor limit", "core 0 stopped", "Root panic", "test", "still running after stock's switch-off"]
    named names bits = case [name | (bit, name) <- zip [0 ..] names, testBit bits bit] of
      [] -> "none"
      found -> intercalate ", " found

-- | The words of a K-form status frame (`forms/k.rs`) that arrived, by name, up to the persistence guard's words
-- (`xm1_trace_wire::guard_progress`).
statusFields :: [Word32] -> [(String, String)]
statusFields words' = concat (zipWith ($) readers words')
  where
    readers =
      [ \w -> [("status", hex w), ("guard_refused", if testBit w 21 then "yes" else "no")] ++ [("core_1_regions", "changed") | testBit w 27, testBit w 7]
      , one "gate_states" hex
      , one "progress" hex
      , one "interrupted_pc" statePc
      , \w -> [("running_a", task 0xff0c (w .&. 0xffff)), ("selected_a", task 0xff0c (w `shiftR` 16))]
      , \w -> [("last_list_change", listChange (w .&. 0x7fff)), ("last_switch", switch (w `shiftR` 16))]
      , one "task_59_link" hex
      , bytes ["state_28", "state_34", "state_59", "state_73"]
      , bytes ["reschedule_a", "dispatch_enabled_a", "handler_context_a", "last_error"]
      , bytes ["timers_a", "timers_b", "global_lock", "channel_3b"]
      , \w -> [("running_b", task 0xfecc (w .&. 0xffff)), ("selected_b", task 0xfecc (w `shiftR` 16))]
      , \w -> [("guard_refusals", show (w `shiftR` 24)), ("guard_core", show (w `shiftR` 23 .&. 1)), ("guard_caller", hex (4 * (w .&. 0x7fffff)))]
      , \w -> [("guard_entry", if w == 0 then "none" else show (w `shiftR` 24 - 1)), ("guard_field", hex (w .&. 0xffffff))]
      , \w -> let status = w `shiftR` 16 .&. 0xff
               in [("backup_requests", show (w .&. 0xffff) ++ " of " ++ show (startRequests (startOf status))), ("start_status", hex status), ("sector_reads", sectorReads (w `shiftR` 24))]
      ]
    -- The owned sector read's byte (`xm1_trace_wire::display_progress::CARD_READS`). An image without it holds 0.
    sectorReads byte
      | not (testBit byte 7) = if byte == 0 then "not present, or not entered" else "unexpected bits " ++ hex byte
      | byte == 0x80 = "none failed"
      | otherwise = "failed: " ++ count 7 (byte `shiftR` 4 .&. 7) ++ " though the card was ready, " ++ count 15 (byte .&. 0xf) ++ " because it never became ready"
    count most n = show n ++ (if n == most then " or more" else "")
    one name show' w = [(name, show' w)]
    bytes names w = [(name, hex (w `shiftR` (8 * index) .&. 0xff)) | (index, name) <- zip [0 ..] names]
    -- A record's low half against its table's; tables end within 64 KiB of their start.
    task table low = case ((low - table) .&. 0xffff) `divMod` 56 of
      (slot, 0) | low /= 0 && slot < 120 -> show (slot + 1)
      _ -> if low == 0 then "none" else hex low
    slotOf offset = case (8 * offset) `divMod` 56 of
      (slot, 0) | slot < 120 -> "task " ++ show (slot + 1)
      _ -> "offset " ++ hex (8 * offset)
    -- Outcome 0 of Task 1 also reads before the first call.
    listChange w = maybe ("outcome " ++ show (w .&. 0x1f)) id (listToMaybe (drop (fromIntegral (w .&. 0x1f)) listOutcomes)) ++ " " ++ slotOf (w `shiftR` 5)
    switch w = case w `shiftR` 10 .&. 7 of
      0 -> "none"
      reason -> maybe ("reason " ++ show reason) id (lookup reason (zip [1 ..] ["save", "save-discard", "irq", "irq-discard"])) ++ " " ++ slotOf (w .&. 0x3ff)

-- | `xm1_trace_wire::scheduler_progress::COUNTERS`.
listOutcomes :: [String]
listOutcomes =
  [ "insert-kept", "insert-selected", "insert-lost", "insert-demoted", "remove-kept", "remove-next", "remove-found", "remove-idle"
  , "reset", "prepare-kept", "prepare-selected", "requeue", "rotate-short", "rotate-kept", "rotate-selected"
  ]

hex :: Word32 -> String
hex w = "0x" ++ showHex w ""

-- | W0's frames: each one's half-bit length in seconds and whether its word arrived with parity.
calibrationOf :: [Frame] -> [(Double, Bool)]
calibrationOf frames = [(frameUnit f, all decodedParity (frameWords f)) | f <- frames, frameKind f == Calibration]

-- | The half-bit length the stream runs at: the median unit of the status and fault frames whose words all passed
-- parity.
streamUnit :: [Frame] -> Maybe Double
streamUnit frames = case sort [frameUnit f | f <- frames, frameKind f /= Calibration, all decodedParity (frameWords f)] of
  [] -> Nothing
  units -> Just (units !! (length units `div` 2))

-- | W0's frames and the frames clocked within 15 % of `unit`.
onStream :: Double -> [Frame] -> [Frame]
onStream unit = filter (\f -> frameKind f == Calibration || abs (frameUnit f / unit - 1) < 0.15)

-- | Video decoded and kept to the stream's own half-bit length and W0.
decodeVideo :: Reading -> [Sample] -> [Frame]
decodeVideo reading samples = maybe id onStream (streamUnit frames) frames
  where
    frames = framesOf (videoRuns reading samples)

-- | The tick length in seconds from W0's first frames that passed parity, at least two: the assignment of those
-- frames to `calibrationHalfBits` in order whose half-bit lengths and sync times best fit one tick length, which a
-- least-squares line of sync time against tick position then gives.
tickOf :: [Frame] -> Maybe Double
tickOf frames
  | length seen < 2 = Nothing
  | otherwise = fmap snd (listToMaybe (sortOn fst [fit chosen | chosen <- choose (length seen) segments]))
  where
    seen = take 4 [(frameTime f, frameUnit f) | f <- frames, frameKind f == Calibration, all decodedParity (frameWords f)]
    -- Each segment's half-bit length and the tick, from W0's start, at which its sync's dark half starts.
    segments = zip calibrationHalfBits (zipWith (\h start -> fromIntegral (start + syncLit * h)) calibrationHalfBits (scanl (+) 0 (map (* oneWordSlots) calibrationHalfBits))) :: [(Int, Double)]
    choose 0 _ = [[]]
    choose _ [] = []
    choose k (x : xs) = map (x :) (choose (k - 1) xs) ++ choose k xs
    fit chosen =
      let hs = map (fromIntegral . fst) chosen
          ps = map snd chosen
          ts = map fst seen
          us = map snd seen
          byUnits = sum us / sum hs
          unitCost = sum [((u - h * byUnits) / (h * byUnits)) ^ (2 :: Int) | (u, h) <- zip us hs]
          meanP = sum ps / fromIntegral (length ps)
          meanT = sum ts / fromIntegral (length ts)
          tick = sum (zipWith (\p t -> (p - meanP) * (t - meanT)) ps ts) / sum [(p - meanP) ^ (2 :: Int) | p <- ps]
          offsets = [t - byUnits * p | (t, p) <- zip ts ps]
          meanO = sum offsets / fromIntegral (length offsets)
          timeCost = sum [((o - meanO) / (10 * byUnits)) ^ (2 :: Int) | o <- offsets]
       in (unitCost + timeCost, tick)

-- | The lamp level a mask-write store to `0xfff893c0` leaves, given the level before it: pin 2 is driven when mask
-- bit 18 is set and is lit at data bit 2 clear.
storeLevel :: Bool -> Word32 -> Bool
storeLevel before value
  | testBit value 18 = not (testBit value 2)
  | otherwise = before

-- | The level after each store (seconds), starting dark.
levelsOfStores :: [(Double, Word32)] -> [(Double, Bool)]
levelsOfStores = go False
  where
    go _ [] = []
    go before ((t, v) : rest) = let l = storeLevel before v in (t, l) : go l rest

-- | Lines "SECONDS LEVEL", LEVEL the lit share of the frame's exposure from 0 to 1.
parseSamples :: String -> Either String [Sample]
parseSamples = traverse line . filter (not . null . words) . lines
  where
    line l = case words l of
      [t, v] | [(time, "")] <- reads t, [(level, "")] <- reads v, level >= 0, level <= 1 -> Right (Sample time level)
      _ -> Left ("bad sample line: " ++ l)
