-- | Domain B's kernel over an image whose domain A kernel is owned: KD3a, KD3b, then KD4a. Each unit is a link (`k*-b.ld`,
-- `own-first-b.ld`, `global-lock-b.ld`, `icb-b.ld`, `witness-core1.ld`) with runs in loader B and one body in domain B's bank.
module Replacement.RootTask.DomainB
  ( Step (..)
  , Unit (..)
  , unitsOf
  , unitName
  , bodyRange
  , filler
  , bankRange
  , pageRange
  , Linked (..)
  , linked
  , Changes (..)
  , SafetyRun (..)
  , safetyRuns
  , domainBChanges
  , domainBOwned
  , strayReferences
  ) where

import qualified A32
import qualified ArmElf as E
import Control.Monad (forM, forM_, unless, when)
import qualified Data.ByteString as B
import Data.Bits (shiftL, testBit, (.&.), (.|.))
import Data.List (nub, sort, sortOn)
import Data.Word (Word32)
import Emulation.Sha256 (sha256, sha256Hex)
import Numeric (showHex)
import Replacement.RootTask.NandGuards (Change (..), branchTarget, guardsPublished, jump, wordAt)
import Replacement.RootTask.RootImage (core1Leaving, core1Stub)
import Replacement.RootTask.WitnessPlacement (censusImages, core0Watch, core1Fault, coreGate, coreGateWords, trapFill)
import qualified Replacement.ShimCheck.ReferenceCensus as Census

-- | KD3a: every family but the scheduler, with core 1's witness. KD3b: the scheduler, the dispatcher and the global lock.
-- KD4a: interrupt control.
data Step = Families | Scheduler | Interrupts deriving (Bounded, Enum, Eq, Show)

data Unit = Core1Witness | Queues | Semaphores | Flags | Helpers | Services | Lifecycle | Records | Cyclic | OwnFirst
  | SchedulerLists | Dispatcher | GlobalLock | InterruptControl
  deriving (Bounded, Enum, Eq, Show)

unitsOf :: Step -> [Unit]
unitsOf Families = [Core1Witness .. OwnFirst]
unitsOf Scheduler = [SchedulerLists .. GlobalLock]
unitsOf Interrupts = [InterruptControl]

-- | The name a stage argument gives the unit's link by.
unitName :: Unit -> String
unitName unit = case unit of
  Core1Witness -> "witness-core1"
  Queues -> "k2"
  Semaphores -> "k3"
  Flags -> "k4"
  Helpers -> "k5"
  Services -> "k7a"
  Lifecycle -> "k7b"
  Records -> "k7c"
  Cyclic -> "k8"
  OwnFirst -> "own-first"
  SchedulerLists -> "k9"
  Dispatcher -> "k10"
  GlobalLock -> "global-lock"
  InterruptControl -> "icb"

-- | Where the unit's body goes, `Nothing` for a unit with none.
bodyRange :: Unit -> Maybe (Word32, Word32)
bodyRange unit = case unit of
  Core1Witness -> Just (0xb2a000, 0xb2bc00)
  Queues -> Just (0xb2bc00, 0xb2f6f0)
  Semaphores -> Just (0xb2f6f0, 0xb30460)
  Flags -> Just (0xb30460, 0xb325f0)
  Helpers -> Just (0xb325f0, 0xb32d60)
  Services -> Just (0xb32d60, 0xb32e50)
  Lifecycle -> Just (0xb32e50, 0xb346e0)
  Records -> Just (0xb346e0, 0xb34bd0)
  Cyclic -> Just (0xb34bd0, 0xb35130)
  SchedulerLists -> Just (0xb35130, 0xb35640)
  Dispatcher -> Just (0xb35640, 0xb357b0)
  OwnFirst -> Nothing
  GlobalLock -> Nothing
  InterruptControl -> Nothing

-- | Domain B's bank, which ends below Root's stack guard, and `xm1_trace_wire::domain_b_progress`.
bankRange, pageRange :: (Word32, Word32)
bankRange = (0xb2a000, 0xb36000)
pageRange = (0xb24600, 0xb25000)

-- | The first word of each of domain B's pages, in ASCII, that the step's units count in.
pageMagics :: Step -> [(Word32, Word32)]
pageMagics step = case step of
  Families -> [(0xb24600, 0x31425048), (0xb24800, 0x31424b54), (0xb24900, 0x3142434c), (0xb24a00, 0x31425254), (0xb24a40, 0x31435254), (0xb24b00, 0x31425943), (0xb24c00, 0x31435943)]
  Scheduler -> [(0xb24d00, 0x31424353), (0xb24e00, 0x31425344)]
  Interrupts -> [(0xb24f00, 0x31424349)]

-- | Refuses an image one of whose domain B pages is unused: that unit is stock's.
domainBOwned :: B.ByteString -> Either String ()
domainBOwned image = case [at | step <- [Families, Scheduler], (at, magic) <- pageMagics step, wordAt image at /= magic] of
  [] -> Right ()
  at : _ -> Left ("domain B is stock's: " ++ hex at ++ " holds no page of KD3a and KD3b")

-- | What the bank holds where no body is: `udf`, undefined in ARM and in Thumb state.
filler :: Word32
filler = 0xe7f0def0

-- | The words of loader B that earlier stages own: K1's timer, and the memory and divide helpers of RT1.
earlierRuns :: [(Word32, Word32)]
earlierRuns = [(0xd3550, 0xd3604), (0xd4a10, 0xd4eec), (0xdd93c, 0xdda50)]

loaderB :: (Word32, Word32)
loaderB = (0xd0000, 0xddaa0)

-- | A unit's link: its nonempty allocated sections, the entries of its functions, and everything its symbols name.
data Linked = Linked {linkedRuns :: [(Word32, B.ByteString)], linkedEntries :: [Word32], linkedLabels :: [Word32]}

-- | Refused: Thumb code, which the interrupt exits of domain B cannot return to, and data.
linked :: B.ByteString -> Either String Linked
linked bytes = do
  elf <- E.parseElf bytes
  forM_ (E.thumbCode elf) $ \at -> Left ("the link has Thumb code at " ++ hex at)
  let sections = [s | s <- E.elfSections elf, E.sectionAllocated s, E.sectionSize s /= 0]
  when (any E.sectionWritable sections) (Left "the link has writable data")
  pure Linked
    { linkedRuns = [(E.sectionAddress s, B.take (fromIntegral (E.sectionSize s)) (B.drop (fromIntegral (E.sectionOffset s)) bytes)) | s <- sections]
    , linkedEntries = nub (sort [E.symbolValue s | s <- E.elfSymbols elf, E.InSection _ <- [E.symbolSection s], E.symbolKind s == E.FunctionSymbol || E.symbolSize s /= 0])
    , linkedLabels = [E.symbolValue s | s <- E.elfSymbols elf, E.InSection _ <- [E.symbolSection s]] }

data Changes = Changes
  { changesMade :: [Change]
  , bodies :: [(Unit, (Word32, Word32))]
  , replacedRuns :: [(Unit, (Word32, Word32))]
  }

-- | The step's changes to @boot@, over the pinned @stock@ loader B. Refused: an image without the persistence guards, KD2's
-- core gate, step gate or tick hook (or ROOT1's stub before it); under KD4a, the safety stage's code without its @safety@ report, or
-- a run of it that differs from the report; a loader B that differs from stock outside `earlierRuns`,
-- the witness's words and the links of the steps before; a run outside loader B and the unit's body range, or over a word an
-- earlier stage owns, except that interrupt control takes trap fill inside an earlier step's run; a bank or a page that is not as the step before left it.
domainBChanges :: Step -> [SafetyRun] -> B.ByteString -> B.ByteString -> [(Unit, Linked)] -> Either String Changes
domainBChanges step safety stock boot links = do
  guardsPublished boot
  check (B.length stock == fromIntegral (snd loaderB - fst loaderB)) "loader B's stock bytes have another length"
  check (map fst links == concatMap unitsOf [minBound .. step]) "the links are not the step's units"
  let runs = [(unit, at, bytes) | (unit, link) <- links, (at, bytes) <- linkedRuns link]
      new = [row | row@(unit, _, _) <- runs, unit `elem` unitsOf step]
      earlier = [row | row@(unit, _, _) <- runs, unit `notElem` unitsOf step]
  if step == Interrupts
    then do
      check (null safety == B.all (== 0) (held (fst safetyBank) (fromIntegral (snd safetyBank - fst safetyBank)))) "the safety stage's code and its report do not go together"
      check (null safety || all (\at -> any (within at . safetyRange) safety) (fst safetyBank : safetyHooks)) "the safety stage's report lacks a hook or its code"
      forM_ safety $ \(SafetyRun span'@(low, high) digest) -> do
        check (inside span' safetyBank || (low `elem` safetyHooks && high == low + 4)) ("the safety stage's report names " ++ hex low)
        check (sha256Hex (sha256 (held low (fromIntegral (high - low)))) == digest) ("the safety stage's run at " ++ hex low ++ " differs from its report")
    else check (null safety) "the safety stage is under this step"
  placed <- forM new (place links)
  forM_ earlier $ \(unit, at, bytes) -> unless (step == Interrupts && at == acquireLoop) $ check (same at bytes) (unitName unit ++ " is not in the image at " ++ hex at)
  let spansOf rows = sort [(at, end at bytes) | (_, at, bytes) <- rows, step == Families || at /= acquireLoop]
  if step == Interrupts
    then do
      check (disjoint (spansOf new)) "two runs overlap"
      forM_ [at | (low, high) <- spansOf new, at <- words' (low, high), any (within at) (spansOf earlier)] $ \at ->
        check (wordAt boot at == trapFill) (hex at ++ " is not trap fill of the step before")
    else check (disjoint (spansOf runs)) "two runs overlap"
  hooks step
  forM_ (words' loaderB) $ \at ->
    unless (any (within at) (earlierRuns ++ [(start, end start bytes) | (_, start, bytes) <- earlier]) || at `elem` [tickLeave, dispatcherPark])
      (check (wordAt boot at == stockAt at) (hex at ++ " differs from stock loader B"))
  let bodyRuns = [(start, end start bytes) | (_, start, bytes) <- earlier, start >= fst bankRange]
      free at = not (any (within at) bodyRuns)
      before = if step == Families then 0 else filler
  forM_ (filter free (words' bankRange)) $ \at -> check (wordAt boot at == before) (hex at ++ " in domain B's bank is not free")
  when (step == Families) $ forM_ (words' pageRange) $ \at -> check (wordAt boot at == 0) (hex at ++ " in domain B's pages is not zero")
  let covered = [(at + offset, wordAt bytes offset) | (_, at, bytes) <- new, offset <- [0, 4 .. fromIntegral (B.length bytes) - 4]]
      fill = [(at, filler) | step == Families, at <- words' bankRange, not (any (within at) [(start, end start bytes) | (_, start, bytes) <- new])]
      heads = [(at, magic) | (at, magic) <- pageMagics step]
      arm = [(enterWord, 1) | step == Families]
  forM_ (pageMagics step) $ \(at, _) -> when (step /= Families) (check (wordAt boot at == 0) (hex at ++ " in domain B's pages is not zero"))
  when (step == Families) (check (wordAt boot enterWord == 0) "core 1's step is already armed")
  pure Changes
    { changesMade = [Change at (wordAt boot at) word | (at, word) <- sortOn fst (covered ++ fill ++ heads ++ arm), wordAt boot at /= word]
    , bodies = [(unit, (at, end at bytes)) | (unit, at, bytes) <- new, at >= fst bankRange]
    , replacedRuns = placed' placed }
  where
    placed' rows = [row | Just row <- rows]
    check ok message = unless ok (Left message)
    end at bytes = at + fromIntegral (B.length bytes)
    same at bytes = held at (B.length bytes) == bytes
      || and [wordAt boot word == wordAt bytes (word - at) || any (within word . safetyRange) safety | word <- words' (at, end at bytes)]
    held at count = B.take count (B.drop (fromIntegral at) boot)
    stockAt at = wordAt stock (at - fst loaderB)
    disjoint spans = and (zipWith (\(_, high) (low, _) -> high <= low) spans (drop 1 spans))
    inside (low, high) (low', high') = low' <= low && high <= high'
    place _ (unit, at, bytes)
      | B.length bytes .&. 3 /= 0 || at .&. 3 /= 0 = Left (unitName unit ++ " has a run of part words")
      | maybe False (inside span') (bodyRange unit) = Right Nothing
      | unit == Core1Witness && at `elem` witnessWords && B.length bytes == 4 = Right Nothing
      | inside span' loaderB && not (any (overlaps span') earlierRuns) && not (any (`within` span') [tickLeave, dispatcherPark]) = Right (Just (unit, span'))
      | otherwise = Left (unitName unit ++ "'s run at " ++ hex at ++ " leaves its places")
      where span' = (at, end at bytes)
    overlaps (low, high) (low', high') = low < high' && low' < high
    -- The words that hold KD2's hooks, before and after core 1's witness takes them over.
    hooks Families = do
      gate <- coreGateWords coreGate 0xb2501c
      check (map (wordAt boot) (take (length gate) [coreGate, coreGate + 4 ..]) == gate) "the core gate is not KD2's"
      leaf <- jump tickHookA 0xb25000
      check (wordAt boot tickHookA == leaf) "0x40b58 does not enter core 0's leaf"
      check (wordAt boot dispatcherPark == 0xeafffffe) "0xd0cf4 does not park core 1"
      check (maybe False (`within` spinBank) (branchTarget stepArm (wordAt boot stepArm))) "the step gate does not lead to the witness's step"
      tick
    hooks _ = do
      parked <- jump (coreGate + 0x30) core1Fault
      watch <- jump tickHookA core0Watch
      check (wordAt boot (coreGate + 0x30) == parked && wordAt boot tickHookA == watch) "core 1's witness is not in the image"
      tick
    tick = do
      direct <- jump tickLeave stepGate
      rooted <- jump tickLeave core1Stub
      stub <- core1Leaving stepGate
      let there = [wordAt boot (core1Stub + 4 * index) | index <- [0 .. fromIntegral (length stub) - 1]]
      check (wordAt boot tickLeave == direct && all (== trapFill) there || wordAt boot tickLeave == rooted && there == stub)
        "0xd0b58 leads neither to the step gate nor through ROOT1's stub"

-- | A run the safety stage (`cold-idle-park`) wrote, end exclusive, with its digest from the stage's report.
data SafetyRun = SafetyRun {safetyRange :: (Word32, Word32), safetySha256 :: String} deriving (Eq, Show)

-- | The report's changed spans but the boot header, which later stages rewrite.
safetyRuns :: [((Word32, Word32), String)] -> [SafetyRun]
safetyRuns spans = [SafetyRun span' digest | (span', digest) <- spans, span' /= (0xaca400, 0xaca420)]

-- | Where the safety stage's code goes, and the words it hooks: W2's call, core 0's bounded waits and core 1's wait loop.
safetyBank :: (Word32, Word32)
safetyBank = (0xb28600, 0xb28800)

safetyHooks :: [Word32]
safetyHooks = [0xb25028, 0xb2806c, 0xb2a0e0]

within :: Word32 -> (Word32, Word32) -> Bool
within at (low, high) = low <= at && at < high

words' :: (Word32, Word32) -> [Word32]
words' (low, high) = [low, low + 4 .. high - 4]

hex :: Word32 -> String
hex at = "0x" ++ showHex at ""

-- | The last word of domain B's tick callback, the step gate it reaches and that gate's last word, the word where domain B's
-- dispatcher parks core 1, the step's bank, and `page::core1::ENTER`.
tickLeave, stepGate, stepArm, dispatcherPark, enterWord :: Word32
tickLeave = 0xd0b58
stepGate = 0x4b500
stepArm = 0x4b514
dispatcherPark = 0xd0cf4
enterWord = 0xb20734

spinBank :: (Word32, Word32)
spinBank = (0xb28000, 0xb28800)

-- | The words `witness-core1.ld` patches.
witnessWords :: [Word32]
witnessWords = [coreGate + 0x30, stepArm, 0xd0288, 0xd029c, 0xd02bc, dispatcherPark, acquireLoop, tickHookA]

-- | Core 0's tick hook, which `HelperCheck.entersWitness` reads.
tickHookA :: Word32
tickHookA = 0x40b58

-- | The heads of the acquire loops the bounded wait goes back to: stock's and K9's (`witness-core1.ld`).
acquireHeads :: [Word32]
acquireHeads = [0xd3998, 0xd3990]

-- | The back-edge of stock's acquire, which KD3b's own acquire covers.
acquireLoop :: Word32
acquireLoop = 0xd39b0

-- | Words of the composed image that name an address inside a replaced run of loader B, other than an entry of the unit's
-- functions or, from its own body, one of its labels, from outside the run: branches in the two loaders, image 4 and the bank, and values and `movw`/`movt` pairs
-- anywhere the census scans. A value that is no word address names no ARM code, `numbers` are data, and a pair the code
-- adds to a base or indexes one with is an offset.
strayReferences :: B.ByteString -> [(Unit, Linked)] -> [(Unit, (Word32, Word32))] -> [(Word32, Word32)]
strayReferences boot links runs = [(site, target) | (site, word, target) <- named ++ paired, target .&. 3 == 0, (site, word) `notElem` numbers, not (word == shotRecord && site >= snd bankRange && site < 0xbf1a00)
  , not (maybe False (within site) (bodyRange Core1Witness) && target `elem` acquireHeads), not (ownLabel site target), not (within site rootCode && target `elem` sectionOffsets)]
  where
    named = [(Census.referenceSite r, Census.referenceWord r, Census.referenceTarget r) | r <- Census.references inCode images extents]
    paired = [(site, target, target) | (site, target, Pointer) <- movePairs boot, any (\e -> Census.extentLow e <= target && target < Census.extentHigh e && target /= Census.extentEntry e && not (within site (Census.extentLow e, Census.extentHigh e))) extents]
    ownLabel site target = or [target `elem` linkedLabels link | (unit, link) <- links, maybe False (within site) (bodyRange unit)]
    images = [(base, B.take (fromIntegral size) (B.drop (fromIntegral base) boot)) | (base, size) <- censusImages]
    -- Root's text and data. Offsets its camera code adds to a data section's address (`saclac/calc/src/stock/motion.rs`).
    rootCode = (0xb3e000, 0xbe45d8)
    sectionOffsets = [0x43334, 0x45694, 0x456a0]
    -- An offset into the shot's job, which Root adds to the job's address.
    shotRecord = 0xdbf58
    -- A word of a table of random words, 900,000 in a table of round numbers, codes in two tables of codes and pointers, the
    -- size of a 416 by 208 buffer of 10 bytes a pixel, a coefficient in a table of signed ones, a table's value, and the bit
    -- mask 0x41110 twice; an entry of a table of codes and values, in stock's image and in the bank's copy.
    numbers = [(0x12e9a88, 0x43404), (0x11f64fc, 0x41110), (0x11f6534, 0x41110), (0x7df418, 0xeae3d924), (0x1157e30, 0xdbba0), (0x13f9fd0, 0xd3008), (0x13f9ff0, 0xd3800), (0x13fa000, 0xd3808), (0xd94754, 0xd3008), (0xe4953c, 0xd3400), (0x10a6ad4, 0xd30dc), (0x62f5f8, 0x42608), (0xb03524, 0x42608)]
    inCode at = any (within at) [(0x40000, 0x4dae0), loaderB, (0x61c400, 0x8a4c00), (0xaca400, 0xb36000)]
    extents = concat [pieces (unit, span') | (unit, span') <- runs]
    pieces (unit, (low, high)) =
      let entries = [at | (unit', link) <- links, unit' == unit, at <- linkedEntries link, within at (low, high), not (testBit at 0)]
          starts = nub (low : entries)
       in [Census.Extent (if at `elem` entries then at else high) at stop | (at, stop) <- zip starts (drop 1 starts ++ [high])]

data PairUse = Pointer | Offset deriving (Eq, Show)

-- | The `movw`/`movt` pairs of `censusImages`: the site, the value and its first use.
movePairs :: B.ByteString -> [(Word32, Word32, PairUse)]
movePairs boot = [(site, value, use) | (base, whole) <- censusImages, let size = min whole (fromIntegral (B.length boot) - min base (fromIntegral (B.length boot))), size >= 8
  , site <- [base, base + 4 .. base + size - 8]
  , let word = wordAt boot site, word .&. 0x0ff00000 == 0x03000000
  , A32.MoveWide _ register low <- [A32.decode site word]
  , (end, high) <- take 1 [(at, high) | at <- [site + 4, site + 8 .. min (base + size - 4) (site + 64)], A32.MoveTop _ register' high <- [A32.decode at (wordAt boot at)], register' == register]
  , let value = high `shiftL` 16 .|. low
        use = firstUse [register] [A32.decode at (wordAt boot at) | at <- [end + 4, end + 8 .. min (base + size - 4) (end + 160)]] ]

-- | The registers that hold the value, through copies and small sums, until one is an index or a term of a sum.
firstUse :: [A32.Reg] -> [A32.Instruction] -> PairUse
firstUse holders code = case code of
  A32.Load _ _ _ _ _ (A32.OffsetRegister _ index _ _) _ : _ | index `elem` holders -> Offset
  A32.Store _ _ _ _ (A32.OffsetRegister _ index _ _) _ : _ | index `elem` holders -> Offset
  A32.DataProcessing _ A32.ADD _ _ left (A32.ShiftedImmediate right _ _) : _ | left `elem` holders || right `elem` holders -> Offset
  A32.DataProcessing _ A32.MOV _ copy _ (A32.ShiftedImmediate from A32.LSL 0) : rest | from `elem` holders -> firstUse (copy : holders) rest
  A32.DataProcessing _ op _ copy from (A32.Immediate _) : rest | op `elem` [A32.ADD, A32.SUB], from `elem` holders -> firstUse (copy : holders) rest
  _ : rest -> firstUse holders rest
  [] -> Pointer
