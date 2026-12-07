{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE OverloadedStrings #-}

-- | Original-versus-owned native pairs of the menu engine wrapper `0xbf95c8`: each case runs stock
-- `FUN_00bf95c8` from the X-M1 1.50 image-5 bytes and the owned `rb_menu_engine_entry` from a
-- linked engine kernel under the same regions, from the same block over real image-4 nodes, with
-- the same service stubs at `0xd52684`, `0xd588b8` and `0xd5b350`. A pair passes when both return,
-- return the same value, restore the callee-saved registers and leave the same block, snapshot
-- slots, last-move pair and service log. A scenario whose notification enters the wrapper again
-- passes when stock returns and the owned run stops at `rb_unit_halt_site` with `EngineBusy` and
-- the stub's return address recorded. Each stock service call must come from the task stack and
-- each owned one from the engine stack. The owned run maps the stock bodies without execute
-- permission, so a transfer into them stops it. Owned-only native cases check that a push's
-- service calls run on the engine stack, that an entry with the busy word set halts with
-- `EngineBusy`, and that a changed lowest or highest guard band word halts with `EngineStackGuard`.
--
-- usage: menu-engine-pair-native --runner RUNNER --elf KERNEL_ELF --id4 ID4 --id5 ID5 --loader LOADER --out DIR
module Main (main) where

import qualified ArmElf as ELF
import Control.Monad (forM, unless, when)
import Data.Aeson (object, (.=))
import Data.Bits (shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.Char (toLower)
import Data.List (find)
import Data.Word (Word32)
import qualified EngineStack as S
import Emulation.NativeObservation (GuestAddress (..), NativeObservation (..), Register (..), RegionId (..), RunnerStatus (..), hexWord32, runnerStatusLabel)
import Emulation.OwnedCase
import FujiAF.JSON (encodeCanonical)
import System.Directory (createDirectoryIfMissing)
import System.Environment (getArgs)
import System.Exit (exitFailure)
import System.FilePath ((</>))

-- * Guest layout

data Layout = Layout {layoutBase :: Word32, layoutEnd :: Word32}

engineCode, frameCode, fillCode, nodesData, registryData, blockArea, snapshotArea, lastMoveArea, stubData, stackArea, exitArea, lowArea, wrapArea :: Layout
engineCode = Layout 0x00bf95c8 0x00bfaf84
frameCode = Layout 0x0061ca2c 0x0061d384
fillCode = Layout 0x007221a0 0x00722218
nodesData = Layout 0x00776000 0x00792000
registryData = Layout 0x0081bab8 0x0081bd00
blockArea = Layout 0x00957000 0x00958000
snapshotArea = Layout 0x0093e000 0x00945000
lastMoveArea = Layout 0x01467000 0x01468000
stubData = Layout 0x00958000 0x0095c000
stackArea = Layout 0x0095c000 0x0095e000
exitArea = Layout 0x0095e000 0x0095e004
lowArea = Layout 0x00000000 0x00001000
wrapArea = Layout 0x0013b000 0x0013d000

blockAddress, stackPointer :: Word32
blockAddress = 0x009571d0
stackPointer = layoutEnd stackArea - 0x10

-- | The stock functions `0xbf95c8` reaches, with their x70view `function-ranges.json` extents at
-- 55436fc85c (the loader's divides and traps, `fill_u32`/`fill_bytes`, the snapshot service and
-- the engine's own functions).
stockFunctions :: [(Word32, Word32)]
stockFunctions =
  [ (0x00bf95c8, 44), (0x00bf976c, 40), (0x00bf9794, 200), (0x00bf985c, 48), (0x00bf988c, 260)
  , (0x00bf9990, 156), (0x00bf9a2c, 48), (0x00bf9a5c, 192), (0x00bf9b1c, 256), (0x00bf9c1c, 808)
  , (0x00bf9f44, 752), (0x00bfa234, 1484), (0x00bfa800, 920), (0x00bfab98, 364), (0x00bfad04, 640)
  , (0x0061ca2c, 744), (0x0061cd14, 264), (0x0061ceac, 104), (0x0061d0e4, 80), (0x0061d1f4, 80), (0x0061d244, 80)
  , (0x007221a0, 40), (0x007221c8, 80) ]

loaderFunctions :: [(Word32, Word32)]
loaderFunctions = [(0x0004d978, 244), (0x0004da6c, 32), (0x00043604, 16), (0x00043614, 12)]

-- | Entry words that identify the supplied images.
anchors :: [(Word32, Word32)]
anchors = [(0x00bf95c8, 0xe92d4818), (0x00bfa234, 0xe92d49f0), (0x0061ceac, 0xe92d4818), (0x007221a0, 0xe52db004)]

-- * Service stubs
--
-- Data at `stubData`: +0 log records, +4 availability answer index, +8 initial-row answer index,
-- +0xc nested entries left, +0x10 the nested event's four words, +0x20 the entry the nested event
-- calls, +0x24 the nested result, +0x40 availability answers, +0x240 initial-row answers, +0x400
-- log records of eight words: tag, r0, r1, r2, r3 and the caller's sp at `logSp`.

logCount, availabilityIndex, initialIndex, nestedLeft, nestedEvent, nestedEntry, nestedResult, availabilityAnswers, initialAnswers, logStart :: Word32
logCount = 0
availabilityIndex = 4
initialIndex = 8
nestedLeft = 0xc
nestedEvent = 0x10
nestedEntry = 0x20
nestedResult = 0x24
availabilityAnswers = 0x40
initialAnswers = 0x240
logStart = 0x400

logRecordBytes, logSp :: Word32
logRecordBytes = 0x20
logSp = 20

data Stub = Availability | InitialRow | Notify deriving (Eq, Show, Enum, Bounded)

stubAddress :: Stub -> Word32
stubAddress stub = case stub of
  Availability -> 0x00d52684
  InitialRow -> 0x00d588b8
  Notify -> 0x00d5b350

stubTag :: Stub -> Word32
stubTag stub = fromIntegral (fromEnum stub + 1)

-- ARM encodings of the few instructions the stubs use.
r0, r1, r2, r3, r4, r5, r6, r12 :: Word32
r0 = 0
r1 = 1
r2 = 2
r3 = 3
r4 = 4
r5 = 5
r6 = 6
r12 = 12

movw, movt :: Word32 -> Word32 -> Word32
movw rd value = 0xe3000000 .|. (((value `shiftR` 12) .&. 0xf) `shiftL` 16) .|. (rd `shiftL` 12) .|. (value .&. 0xfff)
movt rd value = 0xe3400000 .|. (((high `shiftR` 12) .&. 0xf) `shiftL` 16) .|. (rd `shiftL` 12) .|. (high .&. 0xfff)
 where
  high = value `shiftR` 16

-- | An ARM modified immediate.
immediate :: Word32 -> Word32
immediate value = case [(rotation, rotated) | rotation <- [0 .. 15], let rotated = rotateLeft (2 * rotation), rotated < 0x100] of
  (rotation, rotated) : _ -> (rotation `shiftL` 8) .|. rotated
  [] -> error ("not an ARM immediate: " ++ show value)
 where
  rotateLeft amount = if amount == 0 then value else ((value `shiftL` fromIntegral amount) .|. (value `shiftR` fromIntegral (32 - amount))) .&. 0xffffffff

ldr, str :: Word32 -> Word32 -> Word32 -> Word32
ldr rt rn offset = 0xe5900000 .|. (rn `shiftL` 16) .|. (rt `shiftL` 12) .|. offset
str rt rn offset = 0xe5800000 .|. (rn `shiftL` 16) .|. (rt `shiftL` 12) .|. offset

addImmediate, subImmediate, cmpImmediate :: Word32 -> Word32 -> Word32 -> Word32
addImmediate rd rn value = 0xe2800000 .|. (rn `shiftL` 16) .|. (rd `shiftL` 12) .|. immediate value
subImmediate rd rn value = 0xe2400000 .|. (rn `shiftL` 16) .|. (rd `shiftL` 12) .|. immediate value
cmpImmediate _ rn value = 0xe3500000 .|. (rn `shiftL` 16) .|. immediate value

-- | `add rd, rn, rm, lsl #shift`.
addShifted :: Word32 -> Word32 -> Word32 -> Word32 -> Word32
addShifted rd rn rm shift = 0xe0800000 .|. (rn `shiftL` 16) .|. (rd `shiftL` 12) .|. (shift `shiftL` 7) .|. rm

-- | `ldr rt, [rn, rm, lsl #2]`.
ldrIndexed :: Word32 -> Word32 -> Word32 -> Word32
ldrIndexed rt rn rm = 0xe7900000 .|. (rn `shiftL` 16) .|. (rt `shiftL` 12) .|. (2 `shiftL` 7) .|. rm

movImmediate :: Word32 -> Word32 -> Word32
movImmediate rd value = 0xe3a00000 .|. (rd `shiftL` 12) .|. immediate value

push, pop :: [Word32] -> Word32
push registers = 0xe92d0000 .|. foldr (\register mask -> mask .|. (1 `shiftL` fromIntegral register)) 0 registers
pop registers = 0xe8bd0000 .|. foldr (\register mask -> mask .|. (1 `shiftL` fromIntegral register)) 0 registers

blx :: Word32 -> Word32
blx rm = 0xe12fff30 .|. rm

lrRegister, pcRegister, spRegister :: Word32
lrRegister = 14
pcRegister = 15
spRegister = 13

-- | `beq` forward by `words` instructions past the next.
beqForward :: Word32 -> Word32
beqForward words' = 0x0a000000 .|. words'

-- | Logs the call with the arguments its service takes (two, three and four words), then for an answering stub returns the next answer of its queue; the
-- notification stub makes the nested entry while nested entries are left.
stubCode :: Stub -> [Word32]
stubCode stub =
  [ push [r4, r5, r6, lrRegister]
  , movw r4 (layoutBase stubData)
  , movt r4 (layoutBase stubData)
  , ldr r5 r4 logCount
  , addImmediate r6 r4 logStart
  , addShifted r6 r6 r5 5
  , movImmediate r12 (stubTag stub)
  , str r12 r6 0
  , str r0 r6 4
  , str r1 r6 8 ]
    ++ [str r2 r6 12 | stub /= Availability]
    ++ [str r3 r6 16 | stub == Notify]
    ++ [addImmediate r12 spRegister 16, str r12 r6 logSp]
    ++
  [ addImmediate r5 r5 1
  , str r5 r4 logCount ]
    ++ case stub of
      Notify ->
        [ ldr r5 r4 nestedLeft
        , cmpImmediate 0 r5 0
        , beqForward 8
        , subImmediate r5 r5 1
        , str r5 r4 nestedLeft
        , ldr r0 r4 nestedEvent
        , ldr r1 r4 (nestedEvent + 4)
        , ldr r2 r4 (nestedEvent + 8)
        , ldr r3 r4 (nestedEvent + 12)
        , ldr r12 r4 nestedEntry
        , blx r12
        , str r0 r4 nestedResult ]
      _ ->
        let (index, answers) = if stub == Availability then (availabilityIndex, availabilityAnswers) else (initialIndex, initialAnswers)
         in [ ldr r5 r4 index
            , addImmediate r6 r4 answers
            , ldrIndexed r0 r6 r5
            , addImmediate r5 r5 1
            , str r5 r4 index ]
    ++ [pop [r4, r5, r6, pcRegister]]

-- * Scenarios

-- | A block at one node: its record, cursor, total rows and stack depth, with the cursor stack's
-- frames by index and remembered rows by slot; the other words are zero but word 10, which is the
-- record's halfword `+0x28`, and menu-open, which is 1.
data BlockSpec = BlockSpec
  { blockRecord :: Word32
  , blockCursor :: Word32
  , blockTotal :: Word32
  , blockDepth :: Word32
  , blockStack :: [(Word32, Word32)]
  , blockRemembered :: [(Word32, Word32)]
  }

data Scenario = Scenario
  { scenarioId :: String
  , scenarioWhat :: String
  , scenarioBlock :: Maybe BlockSpec
  , scenarioEvent :: (Word32, Word32, Word32, Word32)
  , scenarioNested :: Maybe (Word32, Word32, Word32, Word32)
  , scenarioAvailability :: [Word32]
  , scenarioInitialRows :: [Word32]
  }

-- | Image-4 nodes: the root `0x787acc` (id 0, registry slot 0, 11 rows, rows 5..7 lead to
-- `0x77c5f8`), its child `0x77c5f8` (id `0x2a`, 16 rows, 7 rows per page, row 0 leads to
-- `0x786294`) and that node's child `0x786294` (id `0x2a`, 4 leaf rows). `main` checks these
-- words in the image before any run.
root, page, leaf :: Word32
root = 0x00787acc
page = 0x0077c5f8
leaf = 0x00786294

noSelection :: Word32
noSelection = 0x7ffffffe

offered :: Int -> [Word32]
offered count = replicate count 0

scenarios :: [Scenario]
scenarios =
  [ Scenario "page-down" "kind 4 with id the rows per page on 0x77c5f8: steps to the next page's first row"
      (Just (BlockSpec page 2 16 2 [] [])) (4, 0x2a, 7, 0) Nothing [] []
  , Scenario "page-up" "kind 5 with id the rows per page on 0x77c5f8: steps to its page's first row"
      (Just (BlockSpec page 9 16 2 [] [])) (5, 0x2a, 7, 0) Nothing [] []
  , Scenario "page-node-word-zero" "kind 4 with id 7 and node word 0: seven row steps"
      (Just (BlockSpec page 2 16 2 [] [])) (4, 0, 7, 0) Nothing [] []
  , Scenario "zero-step" "kind 4 with id 0: no move"
      (Just (BlockSpec page 2 16 2 [] [])) (4, 0x2a, 0, 0) Nothing [] []
  , Scenario "push-twice" "kind 0x10 from the root's row 5: pushes into 0x77c5f8, then from its row 0 into 0x786294"
      (Just (BlockSpec root 5 11 1 [] [])) (0x10, 0, 0x1d, 0) Nothing (offered (16 + 4)) [noSelection, noSelection]
  , Scenario "pop-twice" "kind 0x11 from 0x786294 at depth 3: pops to the root"
      (Just (BlockSpec leaf 1 4 3 [(1, 5), (2, 0)] [])) (0x11, 0x2a, 0x1a, 0) Nothing (offered (16 + 11)) [noSelection, noSelection]
  , Scenario "pop-thrice" "kind 0x12 from 0x786294 at depth 3: the third pop, from the root, returns 0"
      (Just (BlockSpec leaf 1 4 3 [(1, 5), (2, 0)] [])) (0x12, 0x2a, 0x1a, 0) Nothing (offered (16 + 11)) [noSelection, noSelection]
  , Scenario "seek-push" "kind 0xe with seek id 0x18 and target 0xbd from the root's row 0: seeks row 5, pushes, then pushes from 0x77c5f8's row 0"
      (Just (BlockSpec root 0 11 1 [] [])) (0xe, 0, 0x18, 0xbd) Nothing (offered (16 + 4)) [noSelection, noSelection]
  , Scenario "open-seek" "kind 1 of slot 0 with seek id 0x17 and target 0xbf: opens the root and steps to row 7"
      Nothing (1, 0, 0x17, 0xbf) Nothing (offered 11) [noSelection]
  , Scenario "seek-push-move-pop" "kind 0xa from the root's row 5 with target 0xbd: pushes into 0x77c5f8, moves down and pops"
      (Just (BlockSpec root 5 11 1 [] [])) (0xa, 0, 1, 0xbd) Nothing (offered (16 + 11)) [noSelection, noSelection]
  , Scenario "nested-move" "a push from the root's row 5 whose notification enters the wrapper again with kind 4 on 0x77c5f8"
      (Just (BlockSpec root 5 11 1 [] [])) (0xe, 0, 0x1d, 0) (Just (4, 0x2a, 1, 0)) (offered 16) [noSelection]
  , Scenario "nested-push" "a push from the root's row 5 whose notification enters the wrapper again with a push from 0x77c5f8's row 0"
      (Just (BlockSpec root 5 11 1 [] [])) (0xe, 0, 0x1d, 0) (Just (0xe, 0x2a, 0x1d, 0)) (offered (4 + 16)) [noSelection, noSelection]
  , Scenario "nested-open" "an open of slot 0 whose notification enters the wrapper again with kind 0x13"
      Nothing (1, 0, 0, 0) (Just (0x13, 0, 0x15, 0)) (offered (11 + 11)) [noSelection, noSelection]
  , Scenario "no-node-move" "kind 4 on an all-zero block: the record at address 0"
      Nothing (4, 0, 1, 0) Nothing [] []
  , Scenario "no-node-close" "kind 2 on an all-zero block"
      Nothing (2, 0, 0x1d, 0) Nothing [] []
  , Scenario "no-node-push" "kind 0xe on an all-zero block: row 0's child word from 0x300"
      Nothing (0xe, 0, 0x1d, 0) Nothing [] []
  , Scenario "empty-slot-open" "kind 1 of the empty registry slot 2: opens the record at address 0"
      Nothing (1, 2, 0, 0) Nothing (offered 3) [noSelection]
  , Scenario "slot-past-registry" "kind 1 of slot 0x86, whose word past the registry is the root"
      Nothing (1, 0x86, 0, 0) Nothing (offered 11) [noSelection]
  , Scenario "wrapped-slot-open" "kind 1 of a slot whose registry word wraps to 0x100: opens the record at 0x200, then seek 0x11 pops to the root and from it"
      Nothing (1, wrappedSlot, 0x11, 0) Nothing (offered (2 + 11)) [noSelection, noSelection]
  , Scenario "default-arm" "kind 3: the default arm returns 0"
      (Just (BlockSpec page 2 16 2 [] [])) (3, 0x2a, 0x1d, 0) Nothing [] []
  , Scenario "no-parent" "kind 0xf on the root: no parent, returns 0"
      (Just (BlockSpec root 5 11 1 [] [])) (0xf, 0, 0x1d, 0) Nothing [] []
  , Scenario "no-child" "kind 0xe from 0x77c5f8's leaf row 14: no child, returns 0"
      (Just (BlockSpec page 14 16 2 [] [])) (0xe, 0x2a, 0x1d, 0) Nothing [] []
  ]

-- | Memory from address 0, which stock reads as a node record when the block's node word is 0
-- and as a registry word for a slot whose `0x81babc + 4 * slot` wraps there: a record at 0 with
-- three rows at 0x300, the word 0x200 at 0x100, and at 0x200 a record whose parent is the root and
-- whose two rows are at 0x340. A slot that reads 0x100 reads its remembered row in `wrapArea`.
lowBytes :: B.ByteString
lowBytes = foldl (\bytes (at, words') -> overlay bytes at (assemble words')) (B.replicate 0x1000 0)
  [ (0, [0x33, 0, 0x104, 7, 0, 0, 1, 0, 0x300, 0, 0x2a])
  , (0x100, [0x200])
  , (0x200, [0x44, 0, 0x105, 7, 0, 0, 1, root, 0x340, 0, 0x10])
  , (0x300, [0x60, 0, 0x61, 0, 0x62, 0, noSelection, 0])
  , (0x340, [0x70, 0, 0x71, 0, noSelection, 0]) ]

-- | The kind-1 slot whose registry word is at 0x100.
wrappedSlot :: Word32
wrappedSlot = (0x100 - 0x0081babc) `div` 4

-- * Cases

data Role = Original | Owned deriving (Eq, Show)

roleLabel :: Role -> String
roleLabel Original = "stock"
roleLabel Owned = "owned"

data Context = Context
  { contextRunner :: FilePath
  , contextOutput :: FilePath
  , contextId4 :: B.ByteString
  , contextId5 :: B.ByteString
  , contextLoader :: B.ByteString
  , contextSegments :: [(Word32, B.ByteString, Permission)]
  , contextOwnedFunctions :: [(Word32, Word32)]
  , contextOwnedEntry :: Word32
  , contextHaltSite :: Word32
  , contextHaltRecord :: Word32
  , contextEngineStack :: EngineStackLayout
  }

-- | `rb_menu_engine_stack_state` and the band `[stackBottom, stackLimit)` below the engine stack
-- `[stackLimit, stackTop)`.
data EngineStackLayout = EngineStackLayout {stackState :: Word32, stackBottom :: Word32, stackLimit :: Word32, stackTop :: Word32}

id4Base, id5Base, loaderBase :: Word32
id4Base = 0x0061c400
id5Base = 0x00bf1a00
loaderBase = 0x00040000

slice :: B.ByteString -> Word32 -> Layout -> B.ByteString
slice image base (Layout low high) = B.take (fromIntegral (high - low)) (B.drop (fromIntegral (low - base)) image)

word :: B.ByteString -> Word32 -> Word32 -> Word32
word image base address = readWordAt image (fromIntegral (address - base))

region :: String -> Layout -> Permission -> B.ByteString -> CaseRegion
region name (Layout low high) permission bytes =
  mkRegion (RegionId name) (GuestAddress (fromIntegral low)) (fromIntegral (high - low)) permission bytes

overlay :: B.ByteString -> Int -> B.ByteString -> B.ByteString
overlay bytes offset value = B.take offset bytes <> value <> B.drop (offset + B.length value) bytes

blockBytes :: B.ByteString -> Maybe BlockSpec -> B.ByteString
blockBytes id4 spec = overlay (B.replicate (size blockArea) 0) (fromIntegral (blockAddress - layoutBase blockArea)) (assemble words')
 where
  size (Layout low high) = fromIntegral (high - low)
  words' = [at offset | offset <- [0, 4 .. 0x42c]]
  at offset = case spec of
    Nothing -> 0
    Just block -> case offset of
      0 -> blockRecord block
      4 -> word id4 id4Base (blockRecord block + 0x28) .&. 0xffff
      8 -> blockCursor block
      0x18 -> blockTotal block
      0x15c -> blockCursor block
      0x424 -> blockDepth block
      0x42c -> 1
      _
        | offset >= 0x384 && offset < 0x424 && (offset - 0x384) `mod` 16 == 0 ->
            maybe 0 id (lookup ((offset - 0x384) `div` 16) (blockStack block))
        | offset >= 0x16c && offset < 0x384 -> maybe 0 id (lookup ((offset - 0x16c) `div` 4) (blockRemembered block))
        | otherwise -> 0

stubDataBytes :: Role -> Context -> Scenario -> B.ByteString
stubDataBytes role context scenario = overlay (overlay (overlay base (fromIntegral availabilityAnswers) (assemble (scenarioAvailability scenario)))
  (fromIntegral initialAnswers) (assemble (scenarioInitialRows scenario))) 0 (assemble header)
 where
  base = B.replicate (fromIntegral (layoutEnd stubData - layoutBase stubData)) 0
  (k, n, i, e) = maybe (0, 0, 0, 0) id (scenarioNested scenario)
  entry = if role == Original then 0x00bf95c8 else contextOwnedEntry context
  header = [0, 0, 0, maybe 0 (const 1) (scenarioNested scenario), k, n, i, e, entry]

sentinel :: Int -> Word32
sentinel n = 0xa5a50000 + fromIntegral n

calleeSaved :: [(Register, Word32)]
calleeSaved = [(R4, sentinel 4), (R5, sentinel 5), (R6, sentinel 6), (R7, sentinel 7), (R8, sentinel 8), (R9, sentinel 9), (R10, sentinel 10), (R11, sentinel 11)]

stubRegions :: [CaseRegion]
stubRegions = [region ("stub-" ++ map toLower (show stub)) (Layout (stubAddress stub) (stubAddress stub + 4 * fromIntegral (length (stubCode stub)))) ReadExecute (assemble (stubCode stub)) | stub <- [minBound .. maxBound]]

stubFunctions :: [(Word32, Word32)]
stubFunctions = [(stubAddress stub, 4 * fromIntegral (length (stubCode stub))) | stub <- [minBound .. maxBound]]

caseSpec :: Context -> Role -> Scenario -> CaseSpec
caseSpec context role scenario =
  CaseSpec
    { caseId = "menu-engine-pair-" ++ scenarioId scenario ++ "-" ++ roleLabel role
    , caseProvenance = "menu-engine pair " ++ scenarioId scenario ++ ": " ++ scenarioWhat scenario
        ++ "; X-M1 1.50 FUN_00bf95c8 and its callees from image 5, the snapshot service and fill helpers from image 4, the loader divides from loader A, node data from image 4"
    , caseExclusion = "one wrapper call with stubbed availability, initial-row and notification services; in an image that links rb_ui_probe_visit it returns at once in the owned run, as stock without the bank's page-entry shim; no scheduler, interrupt or concurrent block change"
    , caseEntry = GuestAddress (fromIntegral (if role == Original then 0x00bf95c8 else contextOwnedEntry context))
    , caseExit = GuestAddress (fromIntegral (layoutBase exitArea))
    , caseRegions = shared ++ code
    , caseFunctions = map (\(address, size) -> (GuestAddress (fromIntegral address), size)) functions
    , caseInitial = [(R0, k), (R1, n), (R2, i), (R3, e)] ++ calleeSaved ++ [(R12, 0), (Sp, stackPointer), (Lr, layoutBase exitArea), (Cpsr, 0x13)]
    , caseExpectedStatus = Returned
    , caseExpectedRegisters = calleeSaved ++ [(Sp, stackPointer)]
    , caseExpectedMemory = []
    , caseIgnoredMemory = []
    , caseCp14Identity = Nothing
    -- Tasks run in SVC mode; the owned role is a kernel case so the wrapper's ldrex/strex execute.
    , caseKernel = case role of
        Original -> Nothing
        Owned -> Just (KernelCase plainLimit (Just (GuestAddress (fromIntegral (contextHaltSite context)))) Nothing Nothing Nothing [] [] Nothing Nothing)
    }
 where
  (k, n, i, e) = scenarioEvent scenario
  stockPermission = if role == Original then ReadExecute else ReadOnly
  id4 = contextId4 context
  shared =
    [ region "id5-engine" engineCode stockPermission (slice (contextId5 context) id5Base engineCode)
    , region "id4-frame" frameCode stockPermission (slice id4 id4Base frameCode)
    , region "id4-fill" fillCode stockPermission (slice id4 id4Base fillCode)
    , region "id4-nodes" nodesData ReadOnly (slice id4 id4Base nodesData)
    , region "id4-registry" registryData ReadOnly (slice id4 id4Base registryData)
    , region "loader" (Layout loaderBase (loaderBase + fromIntegral (B.length (contextLoader context)))) ReadExecute (contextLoader context)
    , region "block" blockArea ReadWrite (blockBytes id4 (scenarioBlock scenario))
    , region "snapshots" snapshotArea ReadWrite (B.replicate (fromIntegral (layoutEnd snapshotArea - layoutBase snapshotArea)) 0)
    , region "last-move" lastMoveArea ReadWrite (B.replicate (fromIntegral (layoutEnd lastMoveArea - layoutBase lastMoveArea)) 0)
    , region "stub-data" stubData ReadWrite (stubDataBytes role context scenario)
    , region "stack" stackArea ReadWrite (B.replicate (fromIntegral (layoutEnd stackArea - layoutBase stackArea)) 0x3c)
    , region "exit" exitArea ReadExecute (assemble [0xe12fff1e])
    , region "low" lowArea ReadOnly lowBytes
    , region "wrap" wrapArea ReadWrite (B.replicate (fromIntegral (layoutEnd wrapArea - layoutBase wrapArea)) 0) ]
      ++ stubRegions
  code = case role of
    Original -> []
    Owned -> [mkRegion (RegionId ("kernel-" ++ drop 2 (hexWord32 address))) (GuestAddress (fromIntegral address)) (B.length bytes) permission bytes | (address, bytes, permission) <- contextSegments context]
  functions = case role of
    Original -> stockFunctions ++ loaderFunctions ++ stubFunctions
    Owned -> contextOwnedFunctions context ++ loaderFunctions ++ stubFunctions

-- | The regions both runs must leave equal.
comparedRegions :: [String]
comparedRegions = ["block", "snapshots", "last-move", "stub-data", "wrap"]

data Outcome = Outcome {outcomeId :: String, outcomeStock :: NativeObservation, outcomeOwned :: NativeObservation, outcomeProblems :: [String]}

runSpec :: Context -> CaseSpec -> IO NativeObservation
runSpec context spec = do
  path <- writeCase (contextOutput context </> caseId spec) spec
  loadObserved (contextRunner context) path

logRecords :: NativeObservation -> Int
logRecords observation = fromIntegral (readWordAt (regionBytesOf observation (RegionId "stub-data")) (fromIntegral logCount))

logSpOffsets :: Int -> [Int]
logSpOffsets count = [fromIntegral (logStart + logRecordBytes * fromIntegral k + logSp) | k <- [0 .. min count maxRecords - 1]]
 where
  maxRecords = fromIntegral ((layoutEnd stubData - layoutBase stubData - logStart) `div` logRecordBytes)

-- | The caller's sp at each logged service call.
loggedSps :: NativeObservation -> [Word32]
loggedSps observation = [readWordAt bytes offset | offset <- logSpOffsets (logRecords observation)]
 where
  bytes = regionBytesOf observation (RegionId "stub-data")

-- | The stub data with each logged sp cleared: the roles call from different stacks.
withoutLoggedSps :: B.ByteString -> B.ByteString
withoutLoggedSps bytes = foldl (\cleared offset -> overlay cleared offset (B.replicate 4 0)) bytes (logSpOffsets (fromIntegral (readWordAt bytes (fromIntegral logCount))))

-- | `UnitEntry::MenuDispatch`, `HaltClass::EngineBusy` and `HaltClass::EngineStackGuard`
-- (`menu_engine::halt`).
menuDispatchEntry, engineBusyClass, engineStackGuardClass :: Word32
menuDispatchEntry = 2
engineBusyClass = 8
engineStackGuardClass = 9

-- | The return address of the notification stub's nested call.
nestedReturn :: Word32
nestedReturn = stubAddress Notify + 4 * fromIntegral (1 + length (takeWhile (/= blx r12) (stubCode Notify)))

-- | `count` words at `at` in the owned run's kernel regions after the run.
kernelWords :: Context -> NativeObservation -> Word32 -> Int -> [Word32]
kernelWords context observation at count =
  case [base | (base, bytes, _) <- contextSegments context, base <= at, at + 4 * fromIntegral count <= base + fromIntegral (B.length bytes)] of
    base : _ ->
      let bytes = regionBytesOf observation (RegionId ("kernel-" ++ drop 2 (hexWord32 base)))
       in [readWordAt bytes (fromIntegral (at - base) + 4 * offset) | offset <- [0 .. count - 1]]
    [] -> []

-- | Problems unless the owned run stopped at `rb_unit_halt_site` with `rb_unit_halt_record`
-- naming the menu dispatch entry, `class` and `argument`.
haltProblems :: Context -> NativeObservation -> Word32 -> Word32 -> [String]
haltProblems context owned class_ argument =
  [ "owned run stopped " ++ runnerStatusLabel (nativeStatus owned) ++ " at " ++ hexWord32 (registerValue owned Pc) ++ ", not at rb_unit_halt_site"
  | registerValue owned Pc /= contextHaltSite context ]
    ++ [ "owned halt record " ++ unwords (map hexWord32 record)
       | let record = kernelWords context owned (contextHaltRecord context) 5
       , case record of
           [_, entry, recorded, value, _] -> (entry, recorded, value) /= (menuDispatchEntry, class_, argument)
           _ -> True ]

-- | Every stock service call is made from the task stack and every owned one from the engine stack.
callStackProblems :: Context -> NativeObservation -> NativeObservation -> [String]
callStackProblems context stock owned =
  [ "stock service call " ++ show index ++ " from sp " ++ hexWord32 sp ++ ", outside the task stack"
  | (index, sp) <- zip [0 :: Int ..] (loggedSps stock), not (layoutBase stackArea <= sp && sp < layoutEnd stackArea) ]
    ++ [ "owned service call " ++ show index ++ " from sp " ++ hexWord32 sp ++ ", outside the engine stack"
       | let layout = contextEngineStack context
       , (index, sp) <- zip [0 :: Int ..] (loggedSps owned), not (stackLimit layout <= sp && sp < stackTop layout) ]

problemsOf :: Context -> Scenario -> NativeObservation -> NativeObservation -> [String]
problemsOf context scenario stock owned =
  [ "stock status " ++ runnerStatusLabel (nativeStatus stock) | nativeStatus stock /= Returned ]
    ++ callStackProblems context stock owned
    ++ case scenarioNested scenario of
      Just _ -> haltProblems context owned engineBusyClass nestedReturn
      Nothing ->
        [ "owned status " ++ runnerStatusLabel (nativeStatus owned) | nativeStatus owned /= Returned ]
          ++ concat
            [ [ "r0 stock " ++ hexWord32 (registerValue stock R0) ++ ", owned " ++ hexWord32 (registerValue owned R0) | registerValue stock R0 /= registerValue owned R0 ]
                ++ [ label ++ " register " ++ show register ++ " not restored"
                   | (label, observation) <- [("stock", stock), ("owned", owned)]
                   , (register, value) <- calleeSaved ++ [(Sp, stackPointer)]
                   , registerValue observation register /= value ]
                ++ [ "owned return left the engine stack busy" | kernelWords context owned (stackState (contextEngineStack context)) 1 /= [0] ]
                ++ [ name ++ " differs at " ++ show (take 6 differing)
                   | name <- comparedRegions
                   , let compared role = (if name == "stub-data" then withoutLoggedSps else id) (regionBytesOf role (RegionId name))
                         differing = [change | change@(offset, _, _) <- changedWords (compared stock) (compared owned), (name, offset) /= ("stub-data", hexWord32 nestedEntry)]
                   , not (null differing) ]
            | nativeStatus stock == Returned && nativeStatus owned == Returned ]

changedWords :: B.ByteString -> B.ByteString -> [(String, String, String)]
changedWords left right =
  [ (hexWord32 (fromIntegral offset), hexWord32 (readWordAt left offset), hexWord32 (readWordAt right offset))
  | offset <- [0, 4 .. min (B.length left) (B.length right) - 4]
  , B.take 4 (B.drop offset left) /= B.take 4 (B.drop offset right) ]

runScenario :: Context -> Scenario -> IO Outcome
runScenario context scenario = do
  stock <- runSpec context (caseSpec context Original scenario)
  owned <- runSpec context (caseSpec context Owned scenario)
  let calls = logRecords stock
      problems = problemsOf context scenario stock owned ++ ["stock made no service call" | calls == 0 && scenarioId scenario `notElem` quiet]
  pure (Outcome (scenarioId scenario) stock owned problems)
 where
  quiet = ["page-down", "page-up", "page-node-word-zero", "zero-step", "default-arm", "no-parent", "no-child", "no-node-push", "empty-slot-open"]

-- | A control changes the owned run's first initial-row answer; the pair must then differ.
runControl :: Context -> IO (String, Bool)
runControl context = do
  let scenario = maybe (error "push-twice scenario missing") id (find ((== "push-twice") . scenarioId) scenarios)
      altered = scenario {scenarioInitialRows = 0xa5 : drop 1 (scenarioInitialRows scenario)}
  stock <- runSpec context (caseSpec context Original scenario)
  owned <- runSpec context ((caseSpec context Owned altered) {caseId = "menu-engine-pair-control-initial-row-owned"})
  pure ("control-initial-row", not (null (problemsOf context scenario stock owned)))

-- | An owned-only case: `patches` words written into the kernel image before the run.
data NativeCase = NativeCase
  { nativeId :: String
  , nativeScenario :: String
  , nativePatches :: [(Word32, Word32)]
  , nativeExpect :: Context -> NativeObservation -> [String]
  }

nativeCases :: EngineStackLayout -> [NativeCase]
nativeCases layout =
  [ NativeCase "stub-sp" "push-twice" [] $ \context owned ->
      [ "owned status " ++ runnerStatusLabel (nativeStatus owned) | nativeStatus owned /= Returned ]
        ++ [ "no service call" | null (loggedSps owned) ]
        ++ [ "service call " ++ show index ++ " from sp " ++ hexWord32 sp ++ ", outside the engine stack"
           | (index, sp) <- zip [0 :: Int ..] (loggedSps owned), not (stackLimit (contextEngineStack context) <= sp && sp < stackTop (contextEngineStack context)) ]
  , NativeCase "busy-entry" "push-twice" [(stackState layout, 1)] $ \context owned ->
      haltProblems context owned engineBusyClass (layoutBase exitArea)
        ++ [ "the engine ran" | logRecords owned /= 0 ]
  , NativeCase "guard-band-low" "page-down" [(stackBottom layout, 0)] $ \context owned ->
      haltProblems context owned engineStackGuardClass (stackBottom layout)
  , NativeCase "guard-band-high" "page-down" [(stackLimit layout - 4, 0)] $ \context owned ->
      haltProblems context owned engineStackGuardClass (stackLimit layout - 4)
  ]

runNative :: Context -> NativeCase -> IO (NativeCase, NativeObservation, [String])
runNative context native = do
  let scenario = maybe (error (nativeScenario native ++ " scenario missing")) id (find ((== nativeScenario native) . scenarioId) scenarios)
      patch (base, bytes, permission) = (base, foldl (\patched (at, value) -> if base <= at && at + 4 <= base + fromIntegral (B.length patched) then overlay patched (fromIntegral (at - base)) (assemble [value]) else patched) bytes (nativePatches native), permission)
      patchedContext = context {contextSegments = map patch (contextSegments context)}
  owned <- runSpec patchedContext ((caseSpec patchedContext Owned scenario) {caseId = "menu-engine-native-" ++ nativeId native})
  pure (native, owned, nativeExpect native patchedContext owned)

main :: IO ()
main = do
  arguments <- getArgs
  runner <- required arguments "--runner"
  elfPath <- required arguments "--elf"
  output <- required arguments "--out"
  id4 <- required arguments "--id4" >>= B.readFile
  id5 <- required arguments "--id5" >>= B.readFile
  loader <- required arguments "--loader" >>= B.readFile
  forM_' anchors $ \(address, expected) -> do
    let (image, base) = if address >= id5Base then (id5, id5Base) else (id4, id4Base)
    unless (word image base address == expected) (fail ("image word at " ++ hexWord32 address ++ " is not X-M1 1.50's"))
  unless (B.length loader > 0xda8c && readWordAt loader 0xd978 == 0xe2512001) (fail "--loader is not the X-M1 1.50 loader A image")
  -- The chosen nodes: the root has no parent, row 5's child is 0x77c5f8, whose row 0's child is
  -- 0x786294, whose row 0 has no child.
  let values record = word id4 id4Base (record + 0x20)
      child record row = word id4 id4Base (values record + 8 * row + 4)
  unless (word id4 id4Base (root + 0x1c) == 0 && child root 5 == page && child page 0 == leaf && child leaf 0 == 0
      && child page 14 == 0 && word id4 id4Base (page + 0xc) == 7 && word id4 id4Base (0x0081babc) == root)
    (fail "image 4's nodes are not the ones the scenarios name")
  elfBytes <- B.readFile elfPath
  elf <- either fail pure (ELF.parseElf elfBytes)
  -- A fixed-bank image's in-place words inside images 4 and 5 stay unmapped; the pairs map those images' stock bytes.
  let inStockImage segment = any (\(base, image) -> base <= ELF.segmentAddress segment && ELF.segmentAddress segment < base + fromIntegral (B.length image)) [(id4Base, id4), (id5Base, id5)]
      segments =
        [ (ELF.segmentAddress segment, bytes, permission)
        | segment <- ELF.elfSegments elf, ELF.loadSegment segment, ELF.segmentMemorySize segment > 0, not (inStockImage segment)
        , let file = B.take (fromIntegral (ELF.segmentFileSize segment)) (B.drop (fromIntegral (ELF.segmentOffset segment)) (ELF.elfBytes elf))
              bytes = file <> B.replicate (fromIntegral (ELF.segmentMemorySize segment) - B.length file) 0
              permission
                | ELF.segmentExecutable segment = ReadExecute
                | ELF.segmentWritable segment = ReadWrite
                | otherwise = ReadOnly ]
      inRuntime address = any (\(base, bytes, _) -> base <= address && address < base + fromIntegral (B.length bytes)) segments
      symbol name = maybe (error ("kernel symbol missing: " ++ name)) ELF.symbolValue (find ((== name) . ELF.symbolName) (ELF.elfSymbols elf))
      functions =
        [ (ELF.symbolValue s, ELF.symbolSize s)
        | s <- ELF.elfSymbols elf, ELF.symbolKind s == ELF.FunctionSymbol, ELF.symbolSize s > 0, inRuntime (ELF.symbolValue s) ]
      probe = ELF.symbolValue <$> find ((== "rb_ui_probe_visit") . ELF.symbolName) (ELF.elfSymbols elf)
      returnAt address (base, bytes, permission)
        | base <= address && address < base + fromIntegral (B.length bytes) = (base, overlay bytes (fromIntegral (address - base)) (assemble [0xe12fff1e]), permission)
        | otherwise = (base, bytes, permission)
      patched = maybe segments (\address -> map (returnAt address) segments) probe
  path <- either (fail . show) pure (S.stackPath elf inRuntime "rb_menu_engine_apply")
  let stack = S.pathBytes path
  modal <- either (fail . show) pure (S.stackDepth elf inRuntime "rb_modal_entry")
  let bound = S.checkEngineStack S.taskOneBudget elf inRuntime
      boundText = either id (\report -> "within the engine stack's " ++ show (S.reportEngineStack report) ++ " bytes") bound
  putStrLn ("EngineStack: engine " ++ show stack ++ " on the engine stack, modal " ++ show modal ++ ", " ++ boundText)
  putStrLn ("owned engine stack path: " ++ unwords [S.frameSymbol frame ++ "=" ++ show (S.frameBytes frame) | frame <- S.pathFrames path])
  createDirectoryIfMissing True output
  -- The owned role declares the functions direct branches reach from the wrapper, its halt and `rb_menu_engine_apply`.
  let owner target = find (\(start, size) -> start <= target && target < start + size) functions
      callees (start, size) =
        [ function | at <- [start, start + 4 .. start + size - 4], Just instruction <- [ELF.wordAt elf at]
        , Just target <- [ELF.directBranchTarget at instruction], Just function <- [owner target] ]
      close seen [] = seen
      close seen (function : rest)
        | function `elem` seen = close seen rest
        | otherwise = close (function : seen) (callees function ++ rest)
      reached = close [] [function | name <- ["rb_menu_engine_entry", "rb_unit_halt", "rb_menu_engine_apply"], Just function <- [owner (symbol name)]]
      layout = EngineStackLayout (symbol "rb_menu_engine_stack_state") (symbol "__rb_menu_engine_stack_bottom") (symbol "__rb_menu_engine_stack_limit") (symbol "__rb_menu_engine_stack_top")
      context = Context runner output id4 id5 loader patched (dedupe reached) (symbol "rb_menu_engine_entry") (symbol "rb_unit_halt_site") (symbol "rb_unit_halt_record") layout
  outcomes <- forM scenarios (runScenario context)
  control <- runControl context
  natives <- forM (nativeCases layout) (runNative context)
  let failed = filter (not . null . outcomeProblems) outcomes
      nativeFailed = [(native, problems) | (native, _, problems) <- natives, not (null problems)]
  B.writeFile (output </> "menu-engine-pair-native.json") (encodeCanonical (object
    [ "cases" .= [ object
        [ "id" .= outcomeId outcome
        , "stock_status" .= runnerStatusLabel (nativeStatus (outcomeStock outcome))
        , "owned_status" .= runnerStatusLabel (nativeStatus (outcomeOwned outcome))
        , "result" .= hexWord32 (registerValue (outcomeStock outcome) R0)
        , "service_calls" .= logRecords (outcomeStock outcome)
        , "owned_call_sps" .= map hexWord32 (loggedSps (outcomeOwned outcome))
        , "problems" .= outcomeProblems outcome ] | outcome <- outcomes ]
    , "control" .= object ["id" .= fst control, "differs" .= snd control]
    , "native_cases" .= [ object
        [ "id" .= nativeId native
        , "status" .= runnerStatusLabel (nativeStatus owned)
        , "pc" .= hexWord32 (registerValue owned Pc)
        , "halt_record" .= map hexWord32 (kernelWords context owned (contextHaltRecord context) 5)
        , "call_sps" .= map hexWord32 (loggedSps owned)
        , "problems" .= problems ] | (native, owned, problems) <- natives ]
    , "engine_stack" .= object
        [ "band" .= [hexWord32 (stackBottom layout), hexWord32 (stackLimit layout)]
        , "stack" .= [hexWord32 (stackLimit layout), hexWord32 (stackTop layout)] ]
    , "owned_engine_stack_bytes" .= stack
    , "owned_modal_stack_bytes" .= modal
    , "engine_stack_bound" .= boundText ]))
  mapM_ (\outcome -> putStrLn (outcomeId outcome ++ ": " ++ show (outcomeProblems outcome))) failed
  mapM_ (\(native, problems) -> putStrLn (nativeId native ++ ": " ++ show problems)) nativeFailed
  putStrLn ("ran " ++ show (length outcomes) ++ " stock/owned pairs: " ++ show (length outcomes - length failed) ++ " as expected; "
    ++ show (length natives - length nativeFailed) ++ " of " ++ show (length natives) ++ " native cases as expected; owned engine stack "
    ++ show stack ++ " bytes; control " ++ (if snd control then "differs as required" else "FAILED"))
  when (not (null failed) || not (null nativeFailed) || not (snd control)) exitFailure
 where
  forM_' items action = mapM_ action items
  dedupe = foldr (\item seen -> if any (overlaps item) seen then seen else item : seen) []
  overlaps (a, sa) (b, sb) = a < b + sb && b < a + sa
