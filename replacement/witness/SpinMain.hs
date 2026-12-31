{-# LANGUAGE OverloadedStrings #-}
-- | witness-spin-oracle RUNNER LOADER_A IMAGE_4 K9_LOCK_RUN SPIN_PREFIX WORK RESULT
--
-- The bounded waits at the vector's two back-edges, the critical pair and K9's acquire, over the pinned loader A and
-- image 4 bytes with the K9 lock run and the `SPIN_PREFIX-<run>.bin` runs installed. The tick timer steps at each read
-- and the other core's release is its store at a declared wrap. Each owned row is held to: the stop or return stock
-- reaches with the word free, with the same callee-saved registers, stack pointer, CPSR control bits, lock word and
-- kernel writes; its longest-wait word; its lamp stores; the frame it recorded; and the witness block otherwise
-- unwritten. A bank longer than the waits' own holds KD4c's called wait (vector-wait.ld).
module Main (main) where

import Control.Monad (unless)
import Data.Aeson (object, (.=))
import Data.Bits (shiftL, shiftR, testBit, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import Data.Char (toLower)
import Data.List (sortOn)
import qualified Data.Map.Strict as M
import Data.Maybe (fromMaybe)
import Data.Word (Word32)
import Emulation.NativeObservation
import Emulation.OwnedCase
import FujiAF.JSON (encodeCanonical)
import Replacement.Witness.Decode (waitFields)
import System.Directory (createDirectoryIfMissing)
import System.Environment (getArgs)
import System.Exit (die, exitFailure)
import System.FilePath ((</>))
import System.IO (hFlush, stdout)

data Site = Vector | VectorClaim | CriticalPair | Acquire deriving (Eq, Show, Enum, Bounded)

data Core = Core0 | Core1 deriving (Eq, Show)

-- | When the other core frees the word: never, or at a wrap of the tick timer.
data Release = Held | FreedAt Int deriving (Eq, Show)

data Role = Stock | Owned | OwnedUngated deriving (Eq, Show)

data Row = Row {rowSite :: Site, rowCore :: Core, rowHeld :: Word32, rowRelease :: Release, rowSpr :: [(Word32, Word32)], rowRole :: Role}

data Images = Images {loaderA, image4, lockRun :: B.ByteString, spinRuns :: M.Map String B.ByteString}

globalLock, schedulerLock, lockRecord, holderSite, waiterSite :: Word32
globalLock = 0x400c0804
schedulerLock = 0x400545c0
lockRecord = 0x00980000
holderSite = 0xb210d0
waiterSite = 0x00981000

-- | A wrap every eight reads, so a held word reaches the 200-wrap expiry in about 1,600 passes.
timerStep, timerReload, readsPerWrap :: Int
readsPerWrap = 8
timerReload = 30000
timerStep = timerReload `div` readsPerWrap

lockOf :: Site -> Word32
lockOf site = if site == Acquire then schedulerLock else globalLock

-- | The value the site's own acquisition leaves in the word.
taken :: Row -> Word32
taken row = case (rowSite row, rowCore row) of
  (Acquire, _) -> waiterSite
  (CriticalPair, core) -> criticalTag core
  (_, Core0) -> 0x11
  (_, Core1) -> 0x12

criticalTag :: Core -> Word32
criticalTag Core0 = 0x21
criticalTag Core1 = 0x22

entryOf, stopOf :: Site -> Word32
entryOf site = case site of
  Vector -> 0x40258
  VectorClaim -> 0x402a0
  CriticalPair -> 0x723678
  Acquire -> 0x439d8
stopOf site = case site of
  CriticalPair -> 0x7236a8
  Acquire -> waiterSite
  _ -> 0x402c0

ga :: Word32 -> GuestAddress
ga = GuestAddress . fromIntegral

le :: [Word32] -> B.ByteString
le = B.concat . map word32le

install :: Word32 -> [(Word32, B.ByteString)] -> B.ByteString -> B.ByteString
install base patches bytes = foldl one bytes [(fromIntegral (at - base), new) | (at, new) <- patches]
  where
    one current (offset, new) = B.take offset current <> new <> B.drop (offset + B.length new) current

-- | The witness block with its magic, a one-tick half-bit and the lamp lit.
block :: [(Word32, Word32)] -> B.ByteString
block pokes = install 0 [(offset, word32le value) | (offset, value) <- [(0, 0x314e5457), (0x08, 1), (0x18, 1)] ++ pokes] (B.replicate 0x100 0)

blockBase, longestWaits, spinFrame :: Word32
blockBase = 0x40b20600
longestWaits = 0x80
spinFrame = 0x98

spec :: Images -> String -> Row -> CaseSpec
spec images label row =
  CaseSpec
    { caseId = label
    , caseProvenance = "X-M1 1.50 loader A, image 4 critical pair, K9 acquire and the witness's bounded waits"
    , caseExclusion = "one wait on one core; the other core is the timer's declared store"
    , caseEntry = ga entry
    , caseExit = ga waiterSite
    , caseRegions =
        [ mkRegion (RegionId "loader") (ga 0x40000) (B.length loader) ReadExecute loader
        , mkRegion (RegionId "critical") (ga criticalBase) (B.length critical) ReadExecute critical
        , mkRegion (RegionId "bank") (ga 0xb28000) (B.length bank) ReadExecute bank
        , mkRegion (RegionId "try-lock") (ga tryLock) 12 ReadExecute tryLockCode
        , mkRegion (RegionId "waiter") (ga waiterSite) 4 ReadExecute (le [0xe12fff1e])
        , withCountingTimer timerStep timerReload releases (mkRegion (RegionId "tick-timer") (ga 0xfff91000) 12 ReadOnly (le [0, fromIntegral timerReload, 0x23]))
        , mkRegion (RegionId "global-lock") (ga 0x400c0800) 0x10 ReadWrite (le [0, if lock == globalLock then held else 0, 0, 0])
        , mkRegion (RegionId "scheduler-locks") (ga 0x400545c0) 8 ReadWrite (le [if lock == schedulerLock then held else 0, 0])
        , mkRegion (RegionId "locks-b") (ga 0x400e4580) 8 ReadOnly (le [fromMaybe 0 (lookup 0x400e4580 (rowSpr row)), 0])
        , mkRegion (RegionId "running") (ga 0x40054760) 4 ReadOnly (le [0x4005ff0c + 27 * 56])
        , mkRegion (RegionId "record-a") (ga 0x4004f118) 0x44 ReadOnly (record 0x4004f118)
        , mkRegion (RegionId "record-b") (ga 0x400df0d8) 0x44 ReadOnly (record 0x400df0d8)
        , mkRegion (RegionId "witness") (ga blockBase) 0x100 ReadWrite (block [(at - blockBase, value) | (at, value) <- rowSpr row, at >= blockBase, at < blockBase + 0x100])
        , mkRegion (RegionId "lamp") (ga 0xfff893c0) 4 ReadWrite (le [0])
        , mkRegion (RegionId "critical-count") (ga 0x40a0f824) 4 ReadWrite (le [0])
        , mkRegion (RegionId "roots") (ga 0x0096bd20) 8 ReadOnly (le [rootBase, rootBase])
        , mkRegion (RegionId "root") (ga (rootBase + 0x161c)) 4 ReadOnly (le [tryLock])
        , mkRegion (RegionId "lock-record") (ga lockRecord) 4 ReadOnly (le [lock])
        , mkRegion (RegionId "stack") (ga (stackTop - 0x100)) 0x100 ReadWrite (B.replicate 0x100 0)
        ]
          ++ [mkRegion (RegionId "bank-stack") (ga 0xb29c00) 0x400 ReadWrite (B.replicate 0x400 0) | rowRole row /= Stock]
    , caseFunctions = [(ga start, end - start) | (start, end) <- functions]
    , caseInitial = initial
    , caseExpectedStatus = if ends then (if site == Acquire then Returned else StopAddress) else InstructionBudget
    , caseExpectedRegisters = [(R4, value) | (R4, value) <- initial]
    , caseExpectedMemory = []
    , caseIgnoredMemory = []
    , caseCp14Identity = Just (if rowCore row == Core0 then 0x4003 else 0x4004)
    , caseKernel = Just (KernelCase (InstructionLimit 300000) (if site == Acquire then Nothing else Just (ga (stopOf site))) Nothing Nothing Nothing [] contexts Nothing (Just (ProvenanceRows 131072)))
    }
  where
    site = rowSite row
    lock = lockOf site
    held = if rowRole row == Stock then 0 else rowHeld row
    entry = if rowRole row == OwnedUngated then 0xb28010 else entryOf site
    ends = rowRole row == Stock || endsWait row
    releases = [TimerStore wrap (ga lock) 0 | FreedAt wrap <- [rowRelease row], rowHeld row /= 0]
    record base = install 0 [(at - base, word32le value) | (at, value) <- rowSpr row, at >= base, at < base + 0x44] (B.replicate 0x44 0)
    run name = spinRuns images M.! name
    patches = if rowRole row == Stock then [] else
      [(0x40288, run "vector"), (0x4029c, run "vector-core0"), (0x402bc, run "vector-claim"), (0x4b434, run "gate"), (0x439d8, lockRun images)]
    loader = install 0x40000 patches (loaderA images)
    critical = install criticalBase [(0x723690, run "critical") | rowRole row /= Stock] (B.take 0xd8 (B.drop (fromIntegral (criticalBase - 0x61c400)) (image4 images)))
    bank = run "bank"
    functions = sortOn fst
      [ (0x40204, 0x40258), (0x40258, 0x402a0), (0x402a0, 0x40368), (0x427b8, 0x427d4), (0x427d4, 0x427fc), (0x42828, 0x42830), (0x439d8, 0x43a14), (0x4b434, 0x4b448)
      , (criticalBase, 0x723678), (0x723678, 0x7236b0), (0xb28000, 0xb28010), (0xb28010, 0xb28000 + fromIntegral (B.length bank)), (tryLock, tryLock + 12) ]
    contexts = either error id (mapM (uncurry mkStackContext) ([(ga (stackTop - 0x100), ga stackTop)] ++ [(ga 0xb29c00, ga 0xb29e00) | rowRole row /= Stock]))
    initial = [(register, M.findWithDefault (0xa5a50000 + fromIntegral (fromEnum register)) register arguments) | register <- [R0 .. R12]]
      ++ [(Sp, stackTop), (Lr, waiterSite), (Cpsr, 0xd3)]
    arguments = M.fromList $ case site of
      Acquire -> [(R0, lockRecord)]
      CriticalPair -> [(R4, if rowCore row == Core0 then 0 else 1), (R5, 0x0096bd20), (R6, criticalTag (rowCore row)), (R7, 0x161c), (R8, 0)]
      _ -> []

-- | The root's `+0x161c`: r0 the global lock's address, then loader A's try-lock.
tryLockCode :: B.ByteString
tryLockCode = le [0xe3000804, 0xe344000c, 0xea000000 .|. ((0x427d4 - (tryLock + 16)) `shiftR` 2 .&. 0xffffff)]

criticalBase, tryLock, rootBase, stackTop :: Word32
criticalBase = 0x7235d8
tryLock = 0x00982000
rootBase = 0x00983000
stackTop = 0x00985000

-- | Core 1 at the gated site goes back to stock's loop, which reads no timer, so its word is never freed here.
endsWait :: Row -> Bool
endsWait row = rowHeld row == 0 || (rowRelease row /= Held && not (rowSite row == CriticalPair && rowCore row == Core1 && rowRole row == Owned))

data Lamp = Untouched | Sent deriving (Eq, Show)

data Wanted = Wanted {wantedWait :: Word32, wantedLamp :: Lamp, wantedFrame :: [(String, String)]}

wanted :: Bool -> Row -> Wanted
wanted called row = case (rowHeld row, rowRelease row) of
  (0, _) -> Wanted 0 Untouched []
  _ | rowSite row == CriticalPair && rowCore row == Core1 && rowRole row == Owned -> Wanted 0 Untouched []
  (held, FreedAt wrap)
    | wrap < 200 || rowCore row == Core1 -> Wanted (longest wrap held) Untouched []
    | otherwise -> Wanted (longest 255 held) Sent (frame held)
  (held, Held)
    | rowCore row == Core1 -> Wanted 0 Untouched []
    | otherwise -> Wanted 0 Sent (frame held)
  where
    longest wrap held = fromIntegral (min 255 wrap :: Int) `shiftL` 24 .|. held
    frame held =
      [("running", "28"), ("holder", if held `elem` [1, 0x12, 0x22] then "core 1" else "core 0")]
        ++ case rowSite row of
          Acquire -> ("site", "scheduler acquire") : [("holder_site", "core 0 at 0xb210d0 in K7b lifecycle") | held == holderSite] ++ [("scheduler_lock_b", "core 1") | (0x400e4580, 1) `elem` rowSpr row]
          CriticalPair -> [("site", "critical pair")]
          _ -> [("site", "IRQ vector")]
        ++ [("core_1_interrupt", stage) | called, (at, value) <- rowSpr row, at == vectorStage, Just stage <- [lookup value [(0x22, "lock claimed, depth 2"), (0x1f4, "exit reached, depth 7")]]]
        ++ [("record_class", "3") | (0x4004f118, 3) `elem` rowSpr row]
        ++ [("record_pc", if thumbStatus `elem` rowSpr row then "0xb28100 Thumb" else "0xb28100") | (0x4004f118, 3) `elem` rowSpr row]

-- | `vector_progress::STAGES[1]`. The bank with KD4c's wait puts it in the frame, stage and nesting count.
vectorStage :: Word32
vectorStage = 0x40b206dc

-- | Domain A's record with a Thumb status word.
thumbStatus :: (Word32, Word32)
thumbStatus = (0x4004f118 + 0x38, 0x73)

rows :: [(String, Row)]
rows =
  [ (show site ++ "-" ++ name, Row site Core0 held release [] Owned)
  | site <- [minBound .. maxBound]
  , let held = heldBy site
  , (name, release) <- [("released-before-expiry", FreedAt 3), ("released-at-199", FreedAt 199), ("released-in-blink", FreedAt 230), ("held", Held)]
  ]
    ++ [(show site ++ "-free", Row site Core0 0 Held [] Owned) | site <- [minBound .. maxBound]]
    ++ [ ("Vector-core1-abort", Row Vector Core0 0x12 Held [(0x4004f118, 3), (0x4004f118 + 0x40, 0xb28100)] Owned)
       , ("Vector-core1-thumb-abort", Row Vector Core0 0x12 Held [(0x4004f118, 3), thumbStatus, (0x4004f118 + 0x40, 0xb28100)] Owned)
       , ("Acquire-core1-holder", Row Acquire Core0 1 (FreedAt 230) [(0x400e4580, 1)] Owned)
       , ("Vector-core1-vector-claimed", Row Vector Core0 0x12 Held [(vectorStage, 0x22)] Owned)
       , ("Vector-core1-first-exit-deep", Row Vector Core0 0x12 Held [(vectorStage, 0x1f4)] Owned)
       , ("CriticalPair-core1-gated", Row CriticalPair Core1 0x11 Held [] Owned)
       , ("CriticalPair-core1-gated-free", Row CriticalPair Core1 0 Held [] Owned)
       , ("CriticalPair-core1-ungated-released", Row CriticalPair Core1 0x11 (FreedAt 3) [] OwnedUngated)
       , ("CriticalPair-core1-ungated-released-late", Row CriticalPair Core1 0x11 (FreedAt 230) [] OwnedUngated)
       , ("CriticalPair-core1-ungated-held", Row CriticalPair Core1 0x11 Held [] OwnedUngated)
       ]
  where
    heldBy site = case site of
      Acquire -> holderSite
      CriticalPair -> 0x12
      _ -> 0x22

-- | Every register the stock run leaves that the code after the site reads: r4 to r11, sp and the CPSR control bits.
kept :: [Register]
kept = [R4 .. R11] ++ [Sp]

checks :: Bool -> Row -> CaseSpec -> NativeObservation -> NativeObservation -> [String]
checks called row owned stock subject =
  [ "ends " ++ show (caseOutcome owned subject) | not (outcomeHolds (caseOutcome owned subject)) ]
    ++ (if endsWait row then
          ["register " ++ show register | register <- kept, registerValue stock register /= registerValue subject register]
          ++ ["cpsr control bits" | registerValue stock Cpsr .&. 0x1ff /= registerValue subject Cpsr .&. 0x1ff]
          ++ ["lock word " ++ hexWord32 (lockWord subject) | lockWord subject /= taken row]
          ++ ["r0" | registerValue stock R0 /= registerValue subject R0]
          ++ ["critical count" | region "critical-count" stock /= region "critical-count" subject]
        else ["lock word " ++ hexWord32 (lockWord subject) | lockWord subject /= rowHeld row])
    ++ ["longest wait " ++ hexWord32 (waitOf row subject) | waitOf row subject /= wantedWait want]
    ++ ["another site's longest wait" | any (/= 0) [word "witness" (longestWaits + 4 * other) subject | other <- [0 .. 2], other /= siteIndex (rowSite row)]]
    ++ case wantedLamp want of
      Untouched -> ["lamp stores" | not (null (lampStores subject))] ++ ["a frame was written" | any (/= 0) frameWords]
      Sent -> ["the lamp was not driven" | length (lampStores subject) < 8]
        ++ ["the lamp was not restored" | endsWait row, (not . (`testBit` 2) <$> lastOf (lampStores subject)) /= Just True]
        ++ [name ++ " is not " ++ value | (name, value) <- wantedFrame want, (name, value) `notElem` waitFields frameWords]
        ++ ["the owner word" | endsWait row, word "witness" 0x34 subject /= 0]
    ++ ["the block's configuration changed" | B.take 0x34 (region "witness" subject) /= B.take 0x34 (block [])]
  where
    want = wanted called row
    outcomeHolds outcome = case outcome of
      OutcomeReturned -> endsWait row && rowSite row == Acquire
      OutcomeStopped _ -> endsWait row && rowSite row /= Acquire
      OutcomeNoReturnWithin _ _ -> not (endsWait row)
      _ -> False
    lockWord observation = if lockOf (rowSite row) == globalLock then word "global-lock" 4 observation else word "scheduler-locks" 0 observation
    frameWords = [word "witness" (spinFrame + 4 * index) subject | index <- [0 .. 5]]
    lastOf values = if null values then Nothing else Just (last values)

siteIndex :: Site -> Word32
siteIndex site = case site of
  Vector -> 0
  VectorClaim -> 0
  CriticalPair -> 1
  Acquire -> 2

waitOf :: Row -> NativeObservation -> Word32
waitOf row = word "witness" (longestWaits + 4 * siteIndex (rowSite row))

region :: String -> NativeObservation -> B.ByteString
region name observation = fromMaybe B.empty (lookup (RegionId name) (nativeMemory observation))

word :: String -> Word32 -> NativeObservation -> Word32
word name offset observation = readWordAt (region name observation) (fromIntegral offset)

-- | The words stored to the lamp's port, in order.
lampStores :: NativeObservation -> [Word32]
lampStores observation = [fromIntegral value | OrderedWrite (Write (GuestAddress 0xfff893c0) _) (WriteValue value) <- fromMaybe [] (nativeKernel observation >>= observedOrder)]

main :: IO ()
main = do
  args <- getArgs
  (runner, paths, prefix, work, result) <- case args of
    [r, a, i, k, p, w, o] -> pure (r, [a, i, k], p, w, o)
    _ -> die "usage: witness-spin-oracle RUNNER LOADER_A IMAGE_4 K9_LOCK_RUN SPIN_PREFIX WORK RESULT"
  bytes <- mapM B.readFile paths
  runs <- M.fromList <$> mapM (\name -> (name,) <$> B.readFile (prefix ++ "-" ++ name ++ ".bin")) ["vector", "vector-core0", "vector-claim", "gate", "critical", "bank"]
  images <- case bytes of
    [a, i, k] -> pure (Images a i k runs)
    _ -> die "unreachable inputs"
  createDirectoryIfMissing True work
  let labelled = [(name, row, spec images (map toLower name ++ "-owned") row, spec images (map toLower name ++ "-stock") row {rowRole = Stock}) | (name, row) <- rows]
  stockBatch <- writeBatch (work </> "stock") [stock | (_, _, _, stock) <- labelled]
  ownedBatch <- writeBatch (work </> "owned") [owned | (_, _, owned, _) <- labelled]
  stockRuns <- map snd <$> loadObservedBatch runner stockBatch
  ownedRuns <- map snd <$> loadObservedBatch runner ownedBatch
  let verdicts = [(name, checks (B.length (runs M.! "bank") > 0x5b8) row owned stock subject, subject) | ((name, row, owned, _), stock, subject) <- zip3 labelled stockRuns ownedRuns]
      failed = [name | (name, _ : _, _) <- verdicts]
  mapM_ (\(name, failures, _) -> putStrLn (name ++ ": " ++ if null failures then "holds" else show failures)) verdicts
  hFlush stdout
  createDirectoryIfMissing True result
  L.writeFile (result </> "results.json") (L.fromStrict (encodeCanonical (object
    ["holds" .= null failed, "rows" .= [object ["row" .= name, "failures" .= failures, "instructions" .= show (instructionCount (nativeInstructions subject))] | (name, failures, subject) <- verdicts]])))
  unless (null failed) exitFailure
