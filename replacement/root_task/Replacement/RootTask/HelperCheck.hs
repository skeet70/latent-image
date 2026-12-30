-- | Where the runtime-helper check's runs go (`replacement/witness/witness-check.ld`, `thumb-probe.ld`) and what the image
-- must hold there first.
module Replacement.RootTask.HelperCheck
  ( Run (..)
  , runName
  , runAddress
  , runSpace
  , checkBlock
  , checkRows
  , spinRuns
  , witnessSpaces
  , TickHook (..)
  , tickHook
  , witnessUpdate
  , panicUnits
  , checkPanicUnits
  , Control (..)
  , controlChanges
  ) where

import Control.Monad (forM_, unless)
import Data.Bits ((.&.))
import qualified Data.ByteString as B
import Data.Maybe (listToMaybe)
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.RootTask.NandGuards (Change (..), branchTarget, guardsPublished, jump, wordAt)
import Replacement.RootTask.RootImage (core1Leaving, core1Stub)
import Replacement.RootTask.WitnessPlacement (checkWitnessPatches, core0Watch, core1Fault, coreGate, coreGateWords, trapFill)

-- | `Bank` and `Tables` replace the parent's witness; the rest is new.
data Run = Bank | Tables | Check | Probe | Core1 | Core1Rows | IdleHook | MediaHook deriving (Bounded, Enum, Eq, Show)

-- | The suffix of the run's file.
runName :: Run -> String
runName run = case run of
  Bank -> "bank"
  Tables -> "tables"
  Check -> "check"
  Probe -> "probe"
  Core1 -> "core1"
  Core1Rows -> "core1-rows"
  IdleHook -> "idle-hook"
  MediaHook -> "media-hook"

runAddress, runSpace :: Run -> Word32
runAddress run = case run of
  Bank -> 0xb25000
  Tables -> 0xb29800
  Check -> 0xb28800
  Probe -> 0xb29780
  Core1 -> 0x4a570
  Core1Rows -> 0x49f30
  IdleHook -> 0x69cbf0
  MediaHook -> 0x71fe7c
runSpace run = case run of
  Bank -> 0x1000
  Tables -> 0x400
  Check -> 0xf80
  Probe -> 0x80
  Core1 -> 0x44c
  Core1Rows -> 0x3c0
  IdleHook -> 4
  MediaHook -> 4

-- | Core 0's result block, start and bytes (`page::core0::CHECK`), and core 1's behind the Core1Regions page.
checkBlock, core1Block :: (Word32, Word32)
checkBlock = (0xb206b0, 0x24)
core1Block = (0xa5b0f0, 0x24)

-- | The idle tasks' first word, `push {r11}`, and the owned media task.
idlePush, mediaTask :: Word32
idlePush = 0xe52db004
mediaTask = 0xae0000

-- | The retired spans the runs occupy, and per run its address, the image's bytes and the new ones, the witness's two
-- runs padded with zeros over what they replace. Refused: an image without the NAND and backup-write refusers, without the
-- K form's hooks, or with other bytes where the check goes.
checkRows :: B.ByteString -> [B.ByteString] -> Either String ([(Word32, Word32)], [(Word32, B.ByteString, B.ByteString)])
checkRows boot runs = do
  guardsPublished boot
  check (length runs == length [minBound .. maxBound :: Run]) "a run is missing"
  forM_ placed $ \(run, bytes) -> check (fits (runSpace run) bytes)
    ("the " ++ runName run ++ " run is empty or leaves its space")
  entersWitness boot
  media <- jump (runAddress MediaHook) mediaTask
  check (wordAt boot (runAddress MediaHook) == media) "0x71fe7c does not enter the owned media task"
  check (wordAt boot (runAddress IdleHook) == idlePush) "0x69cbf0 is not the idle tasks' first word"
  forM_ ([(runAddress run, runSpace run) | run <- [Check, Probe]] ++ [checkBlock, core1Block]) $ \(start, bytes) ->
    check (B.all (== 0) (slice start bytes)) ("0x" ++ showHex start " is not zero")
  occupied <- checkWitnessPatches boot [(runAddress run, bytes) | (run, bytes) <- placed, run `elem` [Core1, Core1Rows, IdleHook, MediaHook]]
  pure (occupied, [(runAddress run, slice (runAddress run) (fromIntegral (B.length new)), new) | (run, bytes) <- placed, let new = padded run bytes])
  where
    placed = zip [minBound .. maxBound] runs
    padded run bytes
      | run `elem` [Bank, Tables] = bytes <> B.replicate (fromIntegral (runSpace run) - B.length bytes) 0
      | otherwise = bytes
    slice :: Word32 -> Word32 -> B.ByteString
    slice start bytes = B.take (fromIntegral bytes) (B.drop (fromIntegral start) boot)
    check ok message = unless ok (Left message)

-- | Whether a run is whole words, at least one, within a space of @bytes@.
fits :: Word32 -> B.ByteString -> Bool
fits bytes run = not (B.null run) && B.length run `mod` 4 == 0 && B.length run <= fromIntegral bytes

-- | Refuses an image whose tick or fault dispatch does not enter the witness bank.
entersWitness :: B.ByteString -> Either String ()
entersWitness boot = do
  tick <- jump 0x40b58 (runAddress Bank)
  gate <- coreGateWords coreGate (runAddress Bank + 0x1c)
  core1 <- jump (coreGate + 4 * fromIntegral (length gate) - 4) core1Fault
  watch <- jump 0x40b58 core0Watch
  let held = map (wordAt boot) (take (length gate) [coreGate, coreGate + 4 ..])
  unless ((wordAt boot 0x40b58, held) `elem` [(tick, gate), (watch, init gate ++ [core1])])
    (Left "the image does not enter the K form's tick and fault entries")

-- | The bounded waits' runs (`witness-spin.ld`): the suffix of each one's file, its address and its space.
spinRuns :: [(String, Word32, Word32)]
spinRuns =
  [ ("vector", 0x40288, 4), ("vector-core0", 0x4029c, 4), ("vector-claim", 0x402bc, 4), ("gate", 0x4b434, 0x14)
  , ("step-gate", 0x4b500, 0x18), ("step-hook", 0xd0b58, 4), ("critical", 0x723690, 4), ("bank", 0xb28000, 0x800) ]

-- | Each run of a checked image's witness, start and bytes: the check's, then `spinRuns`.
witnessSpaces :: [(Word32, Word32)]
witnessSpaces = [(runAddress run, runSpace run) | run <- [minBound .. maxBound]] ++ [(start, bytes) | (_, start, bytes) <- spinRuns]

-- | Where core 1's tick callback leaves: to the witness's step gate, or through ROOT1's stub, which goes on there.
data TickHook = ToWitness | ThroughRoot deriving (Eq, Show)

-- | The tick hook of an image that holds the witness link @old@. Refused: any other word at `0xd0b58`, a stub that is not
-- ROOT1's, and a stub without its hook.
tickHook :: B.ByteString -> [B.ByteString] -> Either String TickHook
tickHook boot old = do
  (word, passed) <- case [(word, to) | ((start, 4), run) <- zip witnessSpaces old, start == tickLeave, let word = wordAt run 0, Just to <- [branchTarget tickLeave word]] of
    [found] -> Right found
    _ -> Left "the witness has no branch at 0xd0b58"
  stub <- core1Leaving passed
  rooted <- jump tickLeave core1Stub
  let held = [wordAt boot (core1Stub + 4 * index) | index <- [0 .. fromIntegral (length stub) - 1]]
  case wordAt boot tickLeave of
    here | here == word && all (== trapFill) held -> Right ToWitness
         | here == rooted && held == stub -> Right ThroughRoot
    _ -> Left ("0xd0b58 and 0x" ++ showHex core1Stub " hold neither the witness's tick hook nor ROOT1's")

tickLeave :: Word32
tickLeave = 0xd0b58

-- | The words that take an image from the witness link it holds to a later one, the runs in `witnessSpaces`' order. Refused: an
-- image that does not enter the witness or hold the old runs with zeros after them, an empty run, and a link that changes a
-- run outside the banks. ROOT1's word stands for the link's at `0xd0b58` (`tickHook`).
witnessUpdate :: B.ByteString -> [B.ByteString] -> [B.ByteString] -> Either String [Change]
witnessUpdate boot old new = do
  check (length old == length witnessSpaces && length new == length witnessSpaces) "a run is missing"
  entersWitness boot
  forM_ (zip witnessSpaces old ++ zip witnessSpaces new) $ \((start, space), run) -> check (fits space run) (at start " is empty or leaves its space")
  concat <$> traverse update (zip3 witnessSpaces old new)
  where
    update ((start, space), was, is)
      | was == is && start == tickLeave = [] <$ tickHook boot old
      | was == is = [] <$ check (held start was == was) (at start " does not hold the old run")
      | otherwise = do
          let padded run = run <> B.replicate (fromIntegral space - B.length run) 0
          check (start `elem` banks) (at start " is outside the banks and changes")
          check (held start (padded was) == padded was) (at start " does not hold the old run")
          pure [Change (start + offset) before after | offset <- [0, 4 .. space - 4]
            , let { before = wordAt (padded was) offset; after = wordAt (padded is) offset }, before /= after]
    held start run = B.take (B.length run) (B.drop (fromIntegral start) boot)
    banks = [runAddress Bank, runAddress Tables, runAddress Check, 0xb28000]
    at start message = "0x" ++ showHex start message
    check ok message = unless ok (Left message)

-- | Core 1's witness (`witness-core1.ld`).
core1Bank :: (Word32, Word32)
core1Bank = (0xb2a000, 0xb2bc00)

-- | Each owned panic's `svc` outside the witness's banks and the unit it loads, a `mov r0, #unit` in the two words before it.
-- Further back can be another function's.
panicUnits :: B.ByteString -> [(Word32, Maybe Word32)]
panicUnits boot = go 0
  where
    go from = case B.breakSubstring svc (B.drop from boot) of
      (before, rest)
        | B.null rest -> []
        | at `mod` 4 /= 0 || inBank -> go (at + 1)
        | otherwise -> (address, listToMaybe [word .&. 0xff | back <- [4, 8], back <= address, let word = wordAt boot (address - back), word .&. 0xffffff00 == 0xe3a00000]) : go (at + 4)
        where
          at = from + B.length before
          address = fromIntegral at
          -- Both banks hold the word as W2's constant.
          inBank = any (\(low, high) -> low <= address && address < high) [(runAddress Bank, runAddress Bank + runSpace Bank), core1Bank]
    svc = B.pack [0x4e, 0x54, 0x57, 0xef]

-- | Refuses an image with a panic whose unit its witness would not send whole, and names the panics whose unit is not at the
-- `svc`, as in Root's shared halt. A bank that sends six unit bits ends in `page::code::UNIT_BITS`.
checkPanicUnits :: B.ByteString -> Either String [Word32]
checkPanicUnits boot = do
  forM_ [(at, unit) | (at, Just unit) <- found, unit >= limit] $ \(at, unit) ->
    Left ("the panic at 0x" ++ showHex at (" has unit 0x" ++ showHex unit ", which the image's witness cuts"))
  pure [at | (at, Nothing) <- found]
  where
    found = panicUnits boot
    limit = if wordAt boot 0xb25ffc == 6 then 0x40 else 0x20

-- | A fault the check or the witness must report in the emulator.
data Control
  = LoaderACompare B.ByteString  -- ^ helper 34 wrong; the bytes are the seeded mutants' loader A memory run
  | ProbeWithoutIt  -- ^ the Thumb probe's `itttee` as a `nop`
  | ProbeSvc  -- ^ the Thumb probe's `itttee` as `svc #1`; stock's vector branches to r0 on `svc #0`
  | TickStartPanic  -- ^ an owned panic of unit `0x3f`, line 7, at the entry of stock's tick start, `0x40b5c`
  | Core1ThumbTicks  -- ^ ROOT1's stub takes every tick on core 1 as one that interrupted Thumb code: its `beq` past the report as a `nop`
  | FirstHelperSvc  -- ^ `svc #1` at the entry of `fill_u32`, `0x7221a0`, the first owned helper core 0 runs

-- | The control's words over an image `checkRows` changed.
controlChanges :: Control -> B.ByteString -> Either String [Change]
controlChanges control boot = do
  media <- jump (runAddress MediaHook) (runAddress Check)
  unless (wordAt boot (runAddress MediaHook) == media) (Left "the control's parent does not run the helper check")
  case control of
    LoaderACompare run -> do
      unless (B.length run == fromIntegral (memoryEnd - memoryStart)) (Left "the mutants' run does not span loader A's memory helpers")
      case [change at (wordAt run (at - memoryStart)) | at <- [compareStart, compareStart + 4 .. compareEnd - 4]] of
        changes | any (\c -> changeOld c /= changeNew c) changes -> Right [c | c <- changes, changeOld c /= changeNew c]
        _ -> Left "loader A already holds the mutant"
    ProbeWithoutIt -> probe 0xbf002801
    ProbeSvc -> probe 0xdf012801
    TickStartPanic -> entry 0x40b5c 0xe92d4800 [0xe3a0003f, 0xe3a01007, 0xef57544e]
    Core1ThumbTicks -> entry (core1Stub + 0x1c) 0x0a00000f [0xe1a00000]
    FirstHelperSvc -> entry 0x7221a0 0xe2522002 [0xef000001]
  where
    entry at old new = do
      unless (wordAt boot at == old) (Left ("0x" ++ showHex at " is not the entry the control expects"))
      Right (zipWith change [at, at + 4 ..] new)
    probe new = do
      unless (wordAt boot probeIt == 0xbf072801) (Left "the probe's IT instruction is not where the control expects it")
      Right [change probeIt new]
    change at new = Change at (wordAt boot at) new
    probeIt = runAddress Probe + 0x50
    (memoryStart, compareStart, compareEnd, memoryEnd) = (0x43550, 0x435ac, 0x435e0, 0x43604) :: (Word32, Word32, Word32, Word32)
