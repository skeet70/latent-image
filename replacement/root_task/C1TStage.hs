{-# LANGUAGE OverloadedStrings #-}
-- | C1T: C1's Body B FFBOOT (`4c327e30…bd0b`) plus the declared witness patch list of
-- `private-data/scratch/C1Telemetry/map.md`. FFBOOT offsets equal guest addresses.
module C1TStage (stageC1T, censusC1T) where

import Control.Monad (forM, forM_, unless)
import Data.Aeson (encode, object, (.=))
import qualified Data.Aeson.Key as K
import Data.Aeson.Types (Pair)
import Data.Bits (complement, shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import qualified Data.ByteString.Lazy as L
import Data.List (sortOn)
import Data.Word (Word32)
import qualified ArmElf as E
import qualified EngineStack as S
import qualified Emulation.Sha256 as SHA
import qualified FujiAF.Host as H
import qualified FujiAF.UpdateContainer as U
import qualified Replacement.FixedImage.Record as R
import Replacement.RootTask.WitnessPlacement (coreGateWords, panicSvc, stackGuardPark, stackGuardThunkWords, trapFill)
import Numeric (readHex, showHex)
import System.FilePath ((</>))

data Variant = LampOff | Core1Lamp deriving (Eq)

-- | `ParkLoop` and `StackGuardTrip` are KD1's `cold-witness-control` controls of the same names. `NestedFault` is
-- `ForcedUdf` with an `svc #0x1010` where core 0 would park after W2. The core-1 controls make the panel call, then
-- submit a target to core 1: loader B's first panic thunk, for `Core1Prefetch` stock's no-access plain window, and for
-- `Core1Data` a load from that window at `core1Load`. `Core1LockHeld` faults core 1 at `core1Load` while it holds the
-- global lock. `BackupRefused` withholds the panel call and asks for a backup-register write the guard does not list.
-- `GuardHang` stops core 0 in the backup guard's first call, interrupts masked, before its first tick. `AngularRateCall`
-- makes C1's angular-rate call at every live-view calculation.
data Control = NoControl | TimeScaled | Line56Withheld | PanelWithheld | Core0Hang | Core0HandlerHang | ForcedThunk | ForcedBankSvc | ForcedUdf
  | ParkLoop | StackGuardTrip | NestedFault | Core1Fault | Core1Prefetch | Core1Data | Core1LockHeld | BackupRefused | GuardHang | AngularRateCall
  deriving (Eq, Enum, Bounded)

controlName :: Control -> String
controlName NoControl = "none"
controlName TimeScaled = "time-scaled"
controlName Line56Withheld = "line56-withheld"
controlName PanelWithheld = "2d-withheld"
controlName Core0Hang = "core0-hang"
controlName Core0HandlerHang = "core0-handler-hang"
controlName ForcedThunk = "thunk"
controlName ForcedBankSvc = "bank-svc"
controlName ForcedUdf = "udf"
controlName ParkLoop = "park-loop"
controlName StackGuardTrip = "stack-guard"
controlName NestedFault = "nested-fault"
controlName Core1Fault = "core1-fault"
controlName Core1Prefetch = "core1-prefetch-abort"
controlName Core1Data = "core1-data-abort"
controlName Core1LockHeld = "core1-lock-held"
controlName BackupRefused = "backup-refused"
controlName GuardHang = "guard-hang"
controlName AngularRateCall = "angular-rate"

data Kind = W1 | W3 | W2 | WitnessCode | StateBlock | Thunk | ThunkBranch | GuardThunk | GuardBranch | CoreGate | BankSvc | StrayStore | ControlPatch
  deriving (Eq, Enum, Bounded, Show)

kindName :: Kind -> String
kindName W1 = "w1-branch"
kindName W3 = "w3-branch"
kindName W2 = "w2-call"
kindName WitnessCode = "witness-section"
kindName StateBlock = "state-block"
kindName Thunk = "panic-thunk"
kindName ThunkBranch = "thunk-branch"
kindName GuardThunk = "stack-guard-thunk"
kindName GuardBranch = "stack-guard-branch"
kindName CoreGate = "core-gate"
kindName BankSvc = "bank-svc"
kindName StrayStore = "stray-store"
kindName ControlPatch = "control"

data Patch = Patch {patchKind :: Kind, patchAddress :: Word32, patchBefore :: B.ByteString, patchAfter :: B.ByteString}

specimenDigest :: String
specimenDigest = "4c327e308b25656c9cd6dc803abb545d8a2547e16f001bea78a82555e237bd0b"

selfLoop, callbackReturn, logCall, bankSvc :: Word32
selfLoop = 0xeafffffe
callbackReturn = 0xe8bd8800
logCall = 0xeb00025b
-- | The in-place bank word `svc #0x1010`: W2 decodes it as class 2 without a unit, its saved pc naming the site.
bankSvc = 0xef001010

-- | Owned calls that omit a stock function's output pointer, each with one word replaced by `mov r0, #0`: (site, C1's
-- word). `decide_stationary`'s trace-hook call before `0x6b7820`, which then skips its store; the S1 statistics call of
-- `0x743dc8`; `contrast_log`'s call of `0xee9928`; `centi_log2`'s call of `0xee97f0`. The last three return 0 in C1.
-- The angular-rate call of `0x6b7830` returns a status, so `angularRateLiteral` names `angularRateStub` instead, which
-- passes the address of its last word and branches there.
strayStores :: [(Word32, Word32)]
strayStores = [(0xb0e46c, 0xeb02989d), (0xb8fc3c, 0xe12fff38), (0xb78a04, 0xebffd5ef), (0xb5909c, 0xebfee23d)]

angularRateLiteral, angularRateStub, angularRateEntry :: Word32
angularRateLiteral = 0xb788c8
angularRateStub = 0x45b30
angularRateEntry = 0x6b7830

-- | The retired udf fill runs each loader's witness links into (`replacement/witness/witness-c1-{a,b}.ld`).
fillRunsA, fillRunsB :: [(Word32, Word32)]
fillRunsA = [(0x4a570,0x4a9c0),(0x49f30,0x4a2f0),(0x48b34,0x48edc),(0x48ffc,0x49308),(0x4aa48,0x4ad48),(0x454f4,0x4582c),(0x45830,0x45b40)]
fillRunsB = [(0xda530,0xda980),(0xd9ef0,0xda2b0),(0xd8af4,0xd8e9c),(0xd8fbc,0xd92c8),(0xd2bd8,0xd3008),(0xd54b4,0xd57ec),(0xd57f0,0xd5b00)]

-- | State blocks: core 0's in loader A, core 1's in loader B (`forms::c1::FORM`).
blockA, blockB :: (Word32, Int)
blockA = (0x4a9c0, 0x80)
blockB = (0xda980, 0x40)

-- | Thunk runs and the owned and stock panic loops that branch to them, one 16 B thunk each in this order. Loader A's
-- run then holds the stack-guard thunk, the core gate and the core-1 controls' stub.
thunkRunA, thunkRunB :: (Word32, Word32)
thunkRunA = (0x4971c, 0x49aec)
thunkRunB = (0xd96dc, 0xd9aac)

panicSitesA, panicSitesB :: [Word32]
panicSitesA = [0x42da8, 0x44308, 0x45fac, 0x46100, 0x472ac, 0x4bfa4, 0x4d180, 0x42e30, 0x43a54]
panicSitesB = [0xd3ee8, 0xd4c0c, 0xd53ac, 0xd5bf4, 0xd7164, 0xd726c, 0xdc068, 0xdd140, 0xd3a08]

-- | W2's private stacks: the top 256 B of each thunk run, named through the loader window's uncached alias.
stackTopA, stackTopB, stackBytes :: Word32
stackTopA = 0x40049ae8
stackTopB = 0x400d9aa8
stackBytes = 0x100

-- | `Unit::C1Telemetry` of `replacement/witness/panic`.
thunkUnit :: Word32
thunkUnit = 0x0e

-- | The line a thunk loads: the low half of the patched site's address.
thunkLine :: Word32 -> Word32
thunkLine site = site .&. 0xffff

thunkWords :: Word32 -> [Word32]
thunkWords site =
  [0xe3a00000 .|. thunkUnit, 0xe3001000 .|. ((thunkLine site .&. 0xf000) `shiftL` 4) .|. (thunkLine site .&. 0xfff), panicSvc, selfLoop]

-- | `page::MAGIC_VALUE` and `page::flag::LATCH`.
magicValue, latchFlag :: Word32
magicValue = 0x314e5457
latchFlag = 1

words32 :: [Word32] -> B.ByteString
words32 = B.concat . map U.putWord32

-- | `count` words of the retired fill.
fill :: Int -> B.ByteString
fill count = words32 (replicate count trapFill)

-- | Every maximal run of trap-fill words in an FFBOOT.
fillRuns :: B.ByteString -> [(Word32, Word32)]
fillRuns boot = go 0
  where
    count = B.length boot `div` 4
    filled i = U.word32At boot (4 * i) == trapFill
    go i
      | i >= count = []
      | filled i = let end = until (\j -> j >= count || not (filled j)) (+ 1) i in (at i, at end) : go end
      | otherwise = go (i + 1)
    at i = fromIntegral (4 * i)

-- | W2's private stacks at their loader addresses.
stackSpans :: [(Word32, Word32)]
stackSpans = [(top - stackBytes, top) | alias <- [stackTopA, stackTopB], let top = alias .&. 0xbfffffff]

-- | W2's private stacks and the extents patches place over the retired fill, adjacent ones joined.
occupiedSpans :: [Patch] -> [(Word32, Word32)]
occupiedSpans patches = foldr join [] (sortOn fst (stackSpans ++
  [ (patchAddress p, patchAddress p + fromIntegral (B.length (patchAfter p)))
  | p <- patches, patchBefore p == fill (B.length (patchBefore p) `div` 4) ]))
  where
    join (low, high) ((next, end) : rest) | high == next = (low, end) : rest
    join run rest = run : rest

branchTo :: Bool -> Word32 -> Word32 -> Either String Word32
branchTo link pc target =
  let delta = toInteger target - toInteger pc - 8
  in if delta `mod` 4 == 0 && delta >= -0x2000000 && delta < 0x2000000
    then Right ((if link then 0xeb000000 else 0xea000000) .|. (fromInteger (delta `div` 4) .&. 0xffffff))
    else Left ("no A32 branch from " ++ hex pc ++ " to " ++ hex target)

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""

hexBytes :: B.ByteString -> String
hexBytes = concatMap (\b -> let s = showHex b "" in if length s == 1 then '0' : s else s) . B.unpack

sha :: B.ByteString -> String
sha = SHA.sha256Hex . SHA.sha256

checked :: Either String a -> IO a
checked = either H.failH pure

single :: Kind -> Word32 -> Word32 -> Word32 -> Patch
single kind address before after = Patch kind address (U.putWord32 before) (U.putWord32 after)

symbolIn :: E.Elf -> String -> Either String Word32
symbolIn elf name = case [E.symbolValue s | s <- E.elfSymbols elf, E.symbolName s == name, E.symbolSection s /= E.Undefined] of
  [value] -> Right value
  _ -> Left ("witness ELF lacks one symbol " ++ name)

-- | The witness's allocated sections, each inside one fill run of its loader.
witnessSections :: [(Word32, Word32)] -> E.Elf -> Either String [Patch]
witnessSections runs elf = do
  let allocated = [s | s <- E.elfSections elf, E.sectionAllocated s, E.sectionSize s > 0]
  unless (all (\s -> E.sectionType s == 1 && not (E.sectionWritable s)) allocated)
    (Left "witness ELF has writable or NOBITS allocated sections")
  forM allocated $ \s -> do
    let start = E.sectionAddress s
        end = start + E.sectionSize s
        bytes = B.take (fromIntegral (E.sectionSize s)) (B.drop (fromIntegral (E.sectionOffset s)) (E.elfBytes elf))
    unless (start .&. 3 == 0 && end .&. 3 == 0 && any (\(low, high) -> start >= low && end <= high) runs)
      (Left ("witness section " ++ E.sectionName s ++ " leaves the fill runs"))
    pure (Patch WitnessCode start (fill (fromIntegral (E.sectionSize s) `div` 4)) bytes)

data BankRow = BankRow {bankSite :: Word32, bankFunction :: String, bankReach :: String, bankPatched :: Bool}

parseBankLoops :: B.ByteString -> Either String [BankRow]
parseBankLoops text = mapM row [l | l <- C.lines text, not (C.null l), C.head l /= '#']
  where
    row line = case C.split '\t' line of
      (address : function : reach : disposition : _)
        | [(site, "")] <- readHex (C.unpack address), disposition `elem` ["patch", "keep"] ->
            Right (BankRow site (C.unpack function) (C.unpack reach) (disposition == "patch"))
      _ -> Left ("bad bank loop row: " ++ C.unpack line)

data Inputs = Inputs
  { inputVariant :: Variant
  , inputHalfBit :: Word32
  , inputControl :: Control
  , inputA :: B.ByteString
  , inputB :: B.ByteString
  , inputBank :: B.ByteString
  }

controlPatches :: [BankRow] -> Control -> Either String [Patch]
controlPatches bank control = case control of
  NoControl -> Right []
  TimeScaled -> Right []
  Line56Withheld -> Right [single ControlPatch 0x73c484 0xe92d4800 0xe12fff1e]
  PanelWithheld -> Right [single ControlPatch 0x6d3114 blxR3 0xe3a00000]
  Core0Hang -> Right [single ControlPatch 0x6d3114 blxR3 0xf10c00c0, single ControlPatch 0x6d3118 0xe30b3d58 selfLoop]
  Core0HandlerHang -> Right [single ControlPatch 0x73c484 0xe92d4800 selfLoop]
  ForcedThunk -> jump <$> branchTo False 0x6d3114 0x44308
  ForcedBankSvc -> case [bankSite r | r <- bank, bankPatched r, bankReach r == "panic-branch"] of
    site : _ -> jump <$> branchTo False 0x6d3114 site
    [] -> Left "no patched bank panic site"
  ForcedUdf -> Right [single ControlPatch 0x6d3114 blxR3 trapFill]
  ParkLoop -> Right [single ControlPatch 0x6d3114 blxR3 selfLoop]
  StackGuardTrip -> Right [single ControlPatch 0x69cc34 0x1a000001 0xe320f000]
  NestedFault -> Right [single ControlPatch 0x6d3114 blxR3 trapFill]
  Core1Fault -> submitted (fst thunkRunB)
  Core1Prefetch -> submitted guardedWindow
  -- movw/movt r0, guardedWindow; ldr r0, [r0]; b .
  Core1Data -> (Patch ControlPatch core1Load (fill 4)
    (words32 [0xe3000000, 0xe3400000 .|. guardedWindow `shiftR` 16, 0xe5900000, selfLoop]) :) <$> submitted core1Load
  GuardHang -> Right [single ControlPatch 0xac0ca8 0xeb006c2b selfLoop]
  AngularRateCall -> do
    enter <- branchTo False rootCycle core1Stub
    call <- branchTo True (core1Stub + 24) 0xb11998
    back <- branchTo False (core1Stub + 36) (rootCycle + 4)
    -- push {r0-r3, ip, lr}; C1's call routine with the target at angularRateLiteral and no arguments; pop; the replaced push
    let stub = [ 0xe92d500f, 0xe3000000 .|. (angularRateLiteral .&. 0xf000) `shiftL` 4 .|. angularRateLiteral .&. 0xfff
               , 0xe3400000 .|. angularRateLiteral `shiftR` 16, 0xe5900000, 0xe3a01004, 0xe3a02000, call, 0xe8bd500f, 0xe92d4800, back ]
    Right [single ControlPatch rootCycle 0xe92d4800 enter, Patch ControlPatch core1Stub (fill (length stub)) (words32 stub)]
  Core1LockHeld -> do
    observe <- branchTo True (core1Load + 4) 0xd4210
    try <- branchTo True (core1Load + 24) 0xd4248
    done <- branchTo False (core1Load + 12) (core1Load + 36)
    again <- branchTo False (core1Load + 32) core1Load
    -- Until the lock word is 0x12, core 1's value: observe(0) and, when it differs, try(0, 0x12); then udf.
    let stub = [ 0xe3a00000, observe, 0xe3500012, equal done, 0xe3a00000, 0xe3a01012, try, 0xe3500000, notEqual again, trapFill]
    (Patch ControlPatch core1Load (fill (length stub)) (words32 stub) :) <$> submitted core1Load
  BackupRefused -> do
    call <- branchTo True 0x6d3114 core1Stub
    write <- branchTo True (core1Stub + 16) 0x6a59b8
    -- push {r4, lr}; backup_write(0x1f, 0x3c, 0); mov r0, #0; pop {r4, pc}
    let stub = [0xe92d4010, 0xe3a0001f, 0xe3a0103c, 0xe3a02000, write, 0xe3a00000, 0xe8bd8010]
    Right [single ControlPatch 0x6d3114 blxR3 call, Patch ControlPatch core1Stub (fill (length stub)) (words32 stub)]
  where
    equal branch = branch .&. 0x0fffffff
    notEqual branch = equal branch .|. 0x10000000
    submitted site = do
      call <- branchTo True 0x6d3114 core1Stub
      submit <- branchTo True (core1Stub + 32) 0x6b0aa8
      -- push {r4, lr}; blx r3; mov r4, r0; cpu_submit_call(1, site, sp, 8); mov r0, r4; pop {r4, pc}
      let stub = [ 0xe92d4010, blxR3, 0xe1a04000, 0xe3a00001, movr1 0xe3001000 site, movr1 0xe3401000 (site `shiftR` 16)
                 , 0xe1a0200d, 0xe3a03008, submit, 0xe1a00004, 0xe8bd8010 ]
      Right [single ControlPatch 0x6d3114 blxR3 call, Patch ControlPatch core1Stub (fill (length stub)) (words32 stub)]
    core1Stub = coreGate + 4 * coreGateLimit
    core1Load = thunksEnd (fst thunkRunB) panicSitesB
    guardedWindow = 0x1450000
    rootCycle = 0xf2f6ac
    movr1 opcode value = opcode .|. (value .&. 0xf000) `shiftL` 4 .|. value .&. 0xfff
    blxR3 = 0xe12fff33
    jump branch = [single ControlPatch 0x6d3114 blxR3 branch]

-- | The patch list and the configuration words it stages.
patchList :: Inputs -> Either String ([Patch], [Pair])
patchList inputs = do
  a <- E.parseElf (inputA inputs)
  b <- E.parseElf (inputB inputs)
  bank <- parseBankLoops (inputBank inputs)
  unless (length bank == 217) (Left "the bank loop list is not the 217 sites of bank ELF 4ff9f990")
  tickA <- symbolIn a "xm1_witness_tick_a"
  faultA <- symbolIn a "xm1_witness_fault_a"
  tickB <- symbolIn b "xm1_witness_tick_b"
  faultB <- symbolIn b "xm1_witness_fault_b"
  stackA <- symbolIn a "xm1_witness_stack_a"
  stackB <- symbolIn b "xm1_witness_stack_b"
  unless (stackA == stackTopA && stackB == stackTopB) (Left "witness W2 stacks differ from the declared thunk-run tops")
  codeA <- witnessSections fillRunsA a >>= if inputControl inputs == NestedFault then mapM (nestedSvc (faultA + 0x18)) else pure
  codeB <- witnessSections fillRunsB b
  w1 <- branchTo False 0x40b58 tickA
  w3 <- branchTo False 0xd0b58 tickB
  w2a <- branchTo True 0x40cf4 coreGate
  gate <- coreGateWords coreGate faultA
  coreOneW2 <- branchTo False (coreGate + 4 * fromIntegral (length gate)) faultB
  -- In a core-1-lamp build core 1 goes on to loader B's W2, r4 (which the copy advanced by 32) at the frame again.
  let gateWords = if inputVariant inputs == Core1Lamp then init gate ++ [0xe2444020, coreOneW2] else gate
  unless (length gateWords <= fromIntegral coreGateLimit && last gate == selfLoop) (Left "the core gate's layout changed")
  w2b <- branchTo True 0xd0cf4 faultB
  let thunks (runStart, runEnd) sites = do
        unless (thunksEnd runStart sites + 0x80 <= (runEnd .&. complement 7) - stackBytes)
          (Left "panic thunks reach W2's stack")
        fmap concat . forM (zip [0 ..] sites) $ \(index, site) -> do
          let at = runStart + 16 * index
          jump <- branchTo False site at
          pure [Patch Thunk at (fill 4) (words32 (thunkWords site)), single ThunkBranch site selfLoop jump]
  thunkA <- thunks thunkRunA panicSitesA
  thunkB <- thunks thunkRunB panicSitesB
  let guardThunk = thunksEnd (fst thunkRunA) panicSitesA
  guardJump <- branchTo False stackGuardPark guardThunk
  angularRate <- branchTo False (angularRateStub + 8) angularRateEntry
  let scratch = 0x40000000 .|. (angularRateStub + 12)
      angularRateWords =
        [0xe3000000 .|. (scratch .&. 0xf000) `shiftL` 4 .|. scratch .&. 0xfff, 0xe3400000 .|. (scratch `shiftR` 28) `shiftL` 16 .|. (scratch `shiftR` 16) .&. 0xfff, angularRate, 0]
  control <- controlPatches bank (inputControl inputs)
  let flags = if inputControl inputs == TimeScaled then 0 else latchFlag
      build = R.crc32 (B.concat (map patchAfter (codeA ++ codeB)))
      block (address, bytes) contents = Patch StateBlock address (fill (bytes `div` 4))
        (contents <> B.replicate (bytes - B.length contents) 0)
      patches =
        single W1 0x40b58 callbackReturn w1
          : [single W3 0xd0b58 callbackReturn w3 | inputVariant inputs == Core1Lamp]
          ++ [single W2 0x40cf4 logCall w2a, single W2 0xd0cf4 logCall w2b]
          ++ codeA ++ codeB
          ++ [block blockA (words32 [magicValue, build, inputHalfBit inputs, flags]), block blockB B.empty]
          ++ thunkA ++ thunkB
          ++ [ Patch GuardThunk guardThunk (fill (length stackGuardThunkWords)) (words32 stackGuardThunkWords)
             , single GuardBranch stackGuardPark selfLoop guardJump
             , Patch CoreGate coreGate (fill (length gateWords)) (words32 gateWords) ]
          ++ [single BankSvc (bankSite r) selfLoop bankSvc | r <- bank, bankPatched r]
          ++ [single StrayStore site before 0xe3a00000 | (site, before) <- strayStores]
          ++ [ single StrayStore angularRateLiteral angularRateEntry angularRateStub
             , Patch StrayStore angularRateStub (fill (length angularRateWords)) (words32 angularRateWords) ]
          ++ control
      config =
        [ "variant" .= (if inputVariant inputs == Core1Lamp then "core1-lamp" else "lamp-off" :: String)
        , "half_bit_ticks" .= inputHalfBit inputs, "flags" .= flags, "build" .= hex build
        , "control" .= controlName (inputControl inputs)
        , "entries" .= object ["xm1_witness_tick_a" .= hex tickA, "xm1_witness_fault_a" .= hex faultA
            , "xm1_witness_tick_b" .= hex tickB, "xm1_witness_fault_b" .= hex faultB]
        , "w2_stacks" .= [object ["top" .= hex top, "bytes" .= stackBytes] | top <- [stackTopA, stackTopB]]
        , "thunk_unit" .= thunkUnit, "stack_guard_thunk" .= hex guardThunk, "core_gate" .= hex coreGate
        , "thunks" .= [object ["site" .= hex site, "thunk" .= hex (fst run + 16 * index), "line" .= hex (thunkLine site)]
            | (run, sites) <- [(thunkRunA, panicSitesA), (thunkRunB, panicSitesB)], (index, site) <- zip [0 ..] sites]
        , "bank_sites_kept" .= [object ["site" .= hex (bankSite r), "function" .= bankFunction r] | r <- bank, not (bankPatched r)]
        ]
  pure (patches, config)

-- | Where `coreGateWords` goes, and the words it may take.
coreGate, coreGateLimit :: Word32
coreGate = thunksEnd (fst thunkRunA) panicSitesA + fromIntegral (4 * length stackGuardThunkWords)
coreGateLimit = 14

-- | A witness section with the `cpsid if` at `park` replaced by `bankSvc`.
nestedSvc :: Word32 -> Patch -> Either String Patch
nestedSvc park section
  | park < patchAddress section || at + 4 > B.length bytes = Right section
  | U.word32At bytes at /= 0xf10c00c0 = Left "W2's core-0 entry does not park at its linked offset"
  | otherwise = Right section {patchAfter = B.take at bytes <> words32 [bankSvc] <> B.drop (at + 4) bytes}
  where
    bytes = patchAfter section
    at = fromIntegral (park - patchAddress section)

thunksEnd :: Word32 -> [Word32] -> Word32
thunksEnd runStart sites = runStart + 16 * fromIntegral (length sites)

-- | Applies sorted, disjoint patches, each over its declared preimage.
compose :: B.ByteString -> [Patch] -> Either String B.ByteString
compose parent patches = go 0 (sortOn patchAddress patches)
  where
    go cursor [] = Right (B.drop cursor parent)
    go cursor (p : rest) = do
      let start = fromIntegral (patchAddress p)
          len = B.length (patchBefore p)
      unless (start >= cursor && len == B.length (patchAfter p) && start + len <= B.length parent)
        (Left ("patch at " ++ hex (patchAddress p) ++ " overlaps another or leaves FFBOOT"))
      unless (B.take len (B.drop start parent) == patchBefore p)
        (Left ("preimage differs at " ++ hex (patchAddress p)))
      tailBytes <- go (start + len) rest
      Right (B.take (start - cursor) (B.drop cursor parent) <> patchAfter p <> tailBytes)

-- | Every byte that differs lies in a declared patch.
confined :: B.ByteString -> B.ByteString -> [Patch] -> Bool
confined parent staged patches =
  B.length parent == B.length staged
    && and [inside offset | (offset, (x, y)) <- zip [0 :: Int ..] (B.zip parent staged), x /= y]
  where
    spans = [(fromIntegral (patchAddress p), fromIntegral (patchAddress p) + B.length (patchAfter p)) | p <- patches]
    inside offset = any (\(low, high) -> offset >= low && offset < high) spans

parseControl :: String -> Either String Control
parseControl name = case [c | c <- [minBound .. maxBound], controlName c == name] of
  [c] -> Right c
  _ -> Left ("unknown control " ++ name)

-- | `c1t VARIANT HALF_BIT CONTROL SPECIMEN WITNESS_A WITNESS_B BANK_LOOPS OUTPUT_DIR`
stageC1T :: [String] -> IO ()
stageC1T [variantName, halfBit, controlArg, specimenPath, aPath, bPath, bankPath, output] = do
  variant <- case variantName of
    "lamp-off" -> pure LampOff
    "core1-lamp" -> pure Core1Lamp
    _ -> H.failH "variant is lamp-off or core1-lamp"
  half <- case reads halfBit of
    [(n, "")] | n >= 1 && n <= 0xffff -> pure (fromInteger n)
    _ -> H.failH "half-bit is a tick count from 1 to 65535"
  control <- checked (parseControl controlArg)
  specimen <- H.readRegular 0x2000000 specimenPath
  H.ensure (sha specimen == specimenDigest) "the specimen is not C1's Body B FFBOOT 4c327e30"
  a <- H.readRegular 0x100000 aPath
  b <- H.readRegular 0x100000 bPath
  bank <- H.readRegular 0x100000 bankPath
  (patches, config) <- checked (patchList (Inputs variant half control a b bank))
  staged <- checked (compose specimen patches)
  H.ensure (and [B.take (fromIntegral (high - low)) (B.drop (fromIntegral low) staged) == fill (fromIntegral (high - low) `div` 4)
      | (low, high) <- stackSpans]) "a W2 stack leaves the retired fill or meets a patch"
  H.ensure (confined specimen staged patches) "a byte outside the declared patches differs"
  let row p = object (["kind" .= kindName (patchKind p), "address" .= hex (patchAddress p), "bytes" .= B.length (patchAfter p)]
        ++ if B.length (patchAfter p) <= 16
          then ["before" .= hexBytes (patchBefore p), "after" .= hexBytes (patchAfter p)]
          else ["before_sha256" .= sha (patchBefore p), "after_sha256" .= sha (patchAfter p)])
      counts = [K.fromString (kindName k) .= length (filter ((== k) . patchKind) patches) | k <- [minBound .. maxBound]]
      extents spans = [object ["start" .= hex low, "end" .= hex high] | (low, high) <- spans]
      manifest = object $
        [ "schema" .= (2 :: Int), "specimen_ffboot_sha256" .= specimenDigest, "parent_ffboot_sha256" .= specimenDigest
        , "ffboot_sha256" .= sha staged, "ffboot_bytes" .= B.length staged
        , "fill_runs" .= extents (fillRuns specimen), "occupied" .= extents (occupiedSpans patches)
        , "witness_a_elf_sha256" .= sha a, "witness_b_elf_sha256" .= sha b, "bank_loops_sha256" .= sha bank
        , "changed_bytes" .= length [() | (x, y) <- B.zip specimen staged, x /= y]
        , "counts" .= object counts, "patches" .= map row (sortOn patchAddress patches) ] ++ config
  B.writeFile (output </> "ffboot.bin") staged
  L.writeFile (output </> "manifest.json") (encode manifest)
  putStrLn (sha staged)
stageC1T _ = H.failH "usage: stage-root-telemetry c1t (lamp-off | core1-lamp) HALF_BIT CONTROL SPECIMEN_FFBOOT WITNESS_A_ELF WITNESS_B_ELF BANK_LOOPS OUTPUT_DIR"

-- | Protected spans: every fill run the witness or the thunks may occupy and both state blocks.
protectedSpans :: [(Word32, Word32)]
protectedSpans = fillRunsA ++ fillRunsB ++ [thunkRunA, thunkRunB]
  ++ [(fst blockA, fst blockA + fromIntegral (snd blockA)), (fst blockB, fst blockB + fromIntegral (snd blockB))]

protected :: Word32 -> Bool
protected address = let a = address .&. 0xbfffffff in any (\(low, high) -> a >= low && a < high) protectedSpans

-- | `c1t-census FFBOOT WITNESS_A_ELF WITNESS_B_ELF [WITNESS_B_LAMP_ELF]`: every A32 branch, literal word and movw/movt
-- pair that reaches a protected span from outside it, then each witness root's stack depth.
censusC1T :: [String] -> IO ()
censusC1T (bootPath : elfPaths) | not (null elfPaths) = do
  boot <- H.readRegular 0x2000000 bootPath
  let count = B.length boot `div` 4
      at i = U.word32At boot (4 * i)
      pcOf i = fromIntegral (4 * i) :: Word32
      inside = protected
      branchHits =
        [ (pcOf i, "branch", target) | i <- [0 .. count - 1], let w = at i, not (inside (pcOf i))
        , Just target <- [E.directBranchTarget (pcOf i) w], protected target ]
      literalHits =
        [ (pcOf i, "literal", w) | i <- [0 .. count - 1], let w = at i, not (inside (pcOf i))
        , w .&. 0xbff00000 == 0, w >= 0x40000, protected w ]
      movw w = w .&. 0x0ff00000 == 0x03000000
      movt w = w .&. 0x0ff00000 == 0x03400000
      imm w = ((w `shiftR` 4) .&. 0xf000) .|. (w .&. 0xfff)
      reg w = (w `shiftR` 12) .&. 15
      pairHits =
        [ (pcOf i, "movw-movt", value) | i <- [0 .. count - 1], let w = at i, movw w, not (inside (pcOf i))
        , t : _ <- [[t | j <- [i + 1 .. min (count - 1) (i + 8)], let t = at j, movt t, reg t == reg w]]
        , let value = (imm t `shiftL` 16) .|. imm w, protected value ]
      hits = branchHits ++ literalHits ++ pairHits
  forM_ hits $ \(pc, kind, value) -> putStrLn (unwords ["reference", hex pc, kind, hex value])
  putStrLn ("references " ++ show (length hits))
  forM_ elfPaths $ \path -> do
    elf <- H.readRegular 0x100000 path >>= checked . E.parseElf
    let names = [n | n <- ["xm1_witness_tick", "xm1_witness_tick_core1", "xm1_witness_fault"], any ((== n) . E.symbolName) (E.elfSymbols elf)]
    forM_ names $ \name -> case S.stackPath elf (const True) name of
      Right path' -> putStrLn (unwords ["depth", path, name, show (S.pathBytes path'), unwords [S.frameSymbol f ++ ":" ++ show (S.frameBytes f) | f <- S.pathFrames path']])
      Left refusal -> putStrLn (unwords ["depth", path, name, "refused", show refusal])
censusC1T _ = H.failH "usage: stage-root-telemetry c1t-census FFBOOT WITNESS_ELF..."
