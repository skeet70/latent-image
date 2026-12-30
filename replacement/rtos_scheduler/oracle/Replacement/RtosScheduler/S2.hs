{-# LANGUAGE OverloadedStrings #-}
module Replacement.RtosScheduler.S2 (main) where

import Control.Exception (evaluate)
import Control.Monad (forM, forM_, unless, when)
import Data.Aeson (object, (.=))
import Data.Bits ((.&.), (.|.), shiftL)
import qualified Data.ByteString as B
import Data.Char (toLower)
import Data.List (isPrefixOf, nub, sort, sortOn)
import qualified Data.Map.Strict as M
import Data.Maybe (fromMaybe, isJust)
import Data.Word (Word32)
import Emulation.CachedNativeBatch (cachedObservedBatch, defaultNativeCacheRoot)
import Emulation.NativeObservation
import Emulation.OwnedCase
import Emulation.Sha256 (sha256, sha256Hex)
import FujiAF.JSON (encodeCanonical)
import Numeric (readHex, showHex)
import Replacement.RtosOwnFirst.Artifact (loaderSha256)
import Replacement.RtosOwnFirst.Regions (Domain (..), domainLabel)
import qualified Replacement.RtosOwnFirst.Regions as R
import qualified Replacement.RtosPlatform.Aggregate as Agg
import qualified Replacement.RtosPlatform.Union as Union
import Replacement.RtosScheduler.Oracle (stackBase, stackPointer)
import System.Directory (canonicalizePath, createDirectoryIfMissing, doesPathExist, makeAbsolute, removeDirectoryRecursive, setCurrentDirectory)
import System.Environment (getArgs, lookupEnv)
import System.Exit (exitFailure)
import System.FilePath ((</>), takeDirectory)

-- Values are synthetic except the version-bound loader and layout addresses.
data Entry = Save | Resume | NoSave | Select | FirstEntry | IrqReturn | IrqResume | IrqTail | Doorbell deriving (Eq, Ord, Show, Enum, Bounded)
data Redesign = NullOwnRegisters | NullUnlock | RemoteRestart deriving (Eq, Ord, Show)
data Selection = Same | Other | Null deriving (Eq, Show)
data Role = Stock | StockRepeat | Owned | Equivalent Entry | Mutant Entry | Revert Redesign | KeepAbort | OneRead | NoBarrier deriving (Eq, Show)
newtype CaseIndex = CaseIndex Int deriving (Eq, Ord, Show)
chunks :: [a] -> [[a]]
chunks [] = []
chunks values = let (batch, rest) = splitAt 64 values in batch : chunks rest

newtype LockTag = LockTag Word32 deriving (Eq, Show)
-- | `vfp`: the dispatched task's first word is a VFP move, which traps while FPEXC.EN is clear; the case has no stop
-- address and ends at that word. `savedStatus`: the status word in the interrupt frame the return pops.
-- `lateTerminate`: the IRQ return entered at its selected read, the other core's terminate having landed since the flag read.
data Row = Row { entry :: Entry, selection :: Selection, discarded :: Word32, enabled :: Word32, flags :: Word32, pending :: Word32, cpacr :: Word32, fpexc :: Word32, cpsr :: Word32, lockTag :: LockTag, vfp :: Bool, savedStatus :: Maybe Word32, lateTerminate :: Bool } deriving (Show)
data Image = Image { imageDomain :: Domain, stockBytes :: B.ByteString, ownedBytes :: B.ByteString, imageReloc :: Reloc, imageExtras :: [(Word32, Word32)], imageAggregate :: Maybe ([Agg.AggregateSymbol], [Agg.SectionPlacement], [R.Extent]), imageStaged :: Maybe StagedBank }

-- | A staged FFBOOT's loader in the owned role: its bank body, which the dispatcher branches into, and the counter
-- page that body writes, which no comparison reads.
data StagedBank = StagedBank { bankStart :: Word32, bankBytes :: B.ByteString }

pageAlias :: Domain -> Word32
pageAlias DomainA = 0x40b20a00
pageAlias DomainB = 0x40b24e00

isAggregate :: Image -> Bool
isAggregate image = case imageAggregate image of
  Just _ -> True
  Nothing -> not (null (imageExtras image)) || any (\(a, _) -> not (any (\(lo, hi) -> a >= lo && a < hi) [(0xb00,0xb24),(0x3640,0x37dc),(0x37fc,0x3810)])) (relocRegions (imageReloc image))

extraRegions :: M.Map String (Word32, Word32) -> Domain -> [(Word32, Word32)]
extraRegions symbols domain =
  [ (start, start + size)
  | name <-
      [ "helper_try", "helper_release", "helper_observe"
      , "xm1_platform_veneer_global_lock_helper_try"
      , "xm1_platform_veneer_global_lock_helper_release"
      , "xm1_platform_veneer_global_lock_helper_observe"
      ]
  , Just (address, size) <- [M.lookup name symbols]
  , let start = address - base domain
  ]

-- | (S2-linked offset, aggregate offset, S2 size, aggregate size) for each body.
data Reloc = Reloc [(Word32, Word32, Word32, Word32)]

relocOffset :: Reloc -> Word32 -> Word32
relocOffset (Reloc spans) offset = case [agg + (offset - src) | (src, agg, size, _) <- spans, offset >= src, offset < src + size] of
  (value : _) -> value
  [] -> offset

relocRegions :: Reloc -> [(Word32, Word32)]
relocRegions (Reloc spans) = [(agg, agg + size) | (_, agg, _, size) <- spans]

relocEnd :: Reloc -> Word32 -> Word32
relocEnd (Reloc spans) offset = case [agg + aggSize | (src, agg, s2Size, aggSize) <- spans, offset > src, offset <= src + s2Size] of
  (value : _) -> value
  [] -> offset

parsePlatformSymbols :: FilePath -> IO (M.Map String (Word32, Word32))
parsePlatformSymbols path = do
  lines' <- lines <$> readFile path
  pure (M.fromList [(name, (address, size)) | row <- lines', Just (name, address, size) <- [parseRow row]])
  where
    parseRow row = case words row of
      [a, z, kind, name] | kind `elem` ["T", "t"], Just address <- hexWord a, Just size <- hexWord z -> Just (name, address, size)
      _ -> Nothing
    hexWord text = case text of
      '0' : 'x' : digits -> hexDigits digits
      _ -> hexDigits text
    hexDigits digits = case readHex digits of
      [(value, "")] | value <= toInteger (maxBound :: Word32) -> Just (fromInteger value)
      _ -> Nothing

relocation :: Domain -> M.Map String (Word32, Word32) -> Reloc
relocation domain symbols = Reloc
  [ (entryOffset False e, offsetOf (symbolName e), entrySize e, symbolSize (symbolName e))
  | e <- [minBound .. maxBound]
  ]
  where
    offsetOf name = maybe (error ("missing S2 symbol " ++ name)) (\(address, _) -> address - base domain) (M.lookup name symbols)
    symbolSize name = maybe 0 snd (M.lookup name symbols)
    symbolName e = case e of
      Save -> "xm1_rtos_scheduler_save"
      Resume -> "xm1_rtos_scheduler_resume"
      NoSave -> "xm1_rtos_scheduler_no_save"
      Select -> "xm1_rtos_scheduler_select"
      FirstEntry -> "xm1_rtos_scheduler_first_entry"
      IrqReturn -> "xm1_rtos_scheduler_irq_return"
      IrqResume -> "xm1_rtos_scheduler_irq_resume"
      IrqTail -> "xm1_rtos_scheduler_irq_tail"
      Doorbell -> "xm1_rtos_scheduler_doorbell"
    entrySize e = case e of
      Save -> 0x28
      Resume -> 0x20
      NoSave -> 0x1c
      Select -> 0x84
      FirstEntry -> 0x34
      IrqReturn -> 0x48
      IrqResume -> 0x4
      IrqTail -> 0x34
      Doorbell -> 0x24


aggregateFunctions :: Image -> [(Word32, Word32)] -> [(Word32, Word32)]
aggregateFunctions image retained = case imageAggregate image of
  Nothing -> retained
  Just (symbols, placements, carriers) ->
    let b = base (imageDomain image)
        outside (a,z) = all (\(R.Extent (R.GuestAddress lo) (R.GuestAddress hi)) -> b+z <= lo || hi <= b+a) carriers
        spans = filter outside retained
          ++ [(Agg.symbolAddress s-b,Agg.symbolAddress s-b+Agg.symbolSize s) | s <- symbols]
          ++ [(Agg.placementAddress p-b,Agg.placementAddress p-b+Agg.placementBytes p) | p <- placements, Agg.placementBytes p > 0, let section = Agg.placementSection p, section == ".text" || ".text." `isPrefixOf` section]
        merge [] = []
        merge ((a,z):rest) = extend a z rest
        extend a z ((lo,hi):rest) | lo < z = extend a (max z hi) rest
        extend a z rest = (a,z) : merge rest
        -- These entry labels share a fallthrough section with their predecessor.
        continuations = [relocOffset (imageReloc image) (entryOffset False e) | e <- [Select, IrqTail]]
        entries = sort (nub ([entryOffset False e | e <- [minBound..maxBound]] ++ [Agg.symbolAddress s-b | s <- symbols, Agg.symbolAddress s-b `notElem` continuations]))
     in [(lo,hi) | (a,z) <- merge (sortOn fst spans), let cuts = a : filter (\v -> a < v && v < z) entries ++ [z], (lo,hi) <- zip cuts (drop 1 cuts)]
redesignId :: Redesign -> String
redesignId NullOwnRegisters = "null-selection-own-registers"
redesignId NullUnlock = "null-loop-releases-leaked-global-lock"
redesignId RemoteRestart = "remote-terminate-restarts"

base :: Domain -> Word32
base DomainA = 0x40000
base DomainB = 0xd0000

at :: Domain -> Word32 -> Word32
at d offset = base d + offset

ownedAt :: Image -> Role -> Word32 -> Word32
ownedAt image role offset = at (imageDomain image) (if isStock role then offset else relocOffset (imageReloc image) offset)

entryOffset :: Bool -> Entry -> Word32
entryOffset stock e = case e of
  Save -> 0x3640
  Resume -> 0x3668
  NoSave -> 0x3688
  Select -> if stock then 0x36ac else 0x36a4
  FirstEntry -> 0x3728
  IrqReturn -> 0x375c
  IrqResume -> 0x37a4
  IrqTail -> 0x37a8
  Doorbell -> 0xb00

running, context, reschedule, task, config, globalLock, scratch, target, savedStack :: Domain -> Word32
running DomainA = 0x40054760
running DomainB = 0x400e4720
context DomainA = 0x400545a4
context DomainB = 0x400e4564
reschedule DomainA = 0x400546d8
reschedule DomainB = 0x400e4698
task DomainA = 0x4005ff0c
task DomainB = 0x400efecc
config _ = 0x96c000
globalLock _ = 0x400c0804
scratch _ = 0x96d000
target _ = 0x958f00
savedStack _ = 0x959c00

localTag :: Domain -> Word32
localTag DomainA = 0x11
localTag DomainB = 0x12

selected :: Domain -> Row -> Word32
selected d row = case selection row of Same -> task d; Other -> task d + 0x38; Null -> 0

trigger :: Domain -> Row -> [Redesign]
trigger d row =
  [NullOwnRegisters | entry row == IrqReturn, enabled row /= 0, selection row == Null]
  ++ [NullUnlock | loops row, lockTag row == LockTag (localTag d)]
  ++ [RemoteRestart | discarded row == 1, entry row == Save || (entry row == IrqReturn && enabled row /= 0 && selection row == Same)]

loops :: Row -> Bool
loops row = selection row == Null && (entry row `elem` [Save, NoSave, Select] || (entry row == IrqReturn && enabled row /= 0))

rows :: Bool -> Bool -> Domain -> [Row]
rows staged aggregated d =
  [ standard {entry=e, selection=s, discarded=q, cpacr=c, fpexc=f, cpsr=p}
  | e <- [Save, NoSave, Select], s <- [Same, Other], q <- [0,1,2], c <- [0,0x500000,0xf00000], f <- [0,0x40000000], p <- [0x93,0xd3] ]
  ++ [ standard {entry=IrqReturn, selection=s, discarded=q, enabled=en, cpacr=c, fpexc=f, cpsr=p}
     | s <- [Same,Other,Null], q <- [0,1,2], en <- [0,1,2,0x80000000], c <- [0,0xf00000], f <- [0,0x40000000], p <- [0x93,0xd3] ]
  ++ [ standard {entry=e, flags=fl, pending=pe, cpsr=p}
     | e <- [Resume,IrqResume,IrqTail], fl <- [0,4], pe <- [0,0x1234], p <- [0x93,0xd3] ]
  ++ [ standard {entry=FirstEntry, discarded=q, cpsr=p} | q <- [0,1,2], p <- [0x93,0xd3] ]
  ++ [ standard {entry=Doorbell, cpsr=p} | p <- [0x93,0xd3] ]
  ++ [ standard {entry=e, selection=Null, lockTag=LockTag tag, cpsr=p}
     | e <- [NoSave,Select], tag <- [0,localTag d,if d == DomainA then 0x12 else 0x11,0x21,0x22], p <- [0x93,0xd3] ]
  ++ [standard {entry=Save, selection=Null, discarded=q, cpsr=p} | q <- [0,2], p <- [0x93,0xd3]]
  ++ [standard {entry=e, vfp=True, cpsr=p} | staged, e <- [Save, NoSave, Select, IrqReturn], p <- [0x93,0xd3]]
  ++ [ standard {entry=e, selection=Same, cpsr=p, savedStatus=Just w}
     | e <- [IrqResume,IrqTail,IrqReturn], w <- [0x60000013,0x60000113,0x80000153], p <- [0x93,0xd3] ]
  ++ [ standard {entry=IrqReturn, discarded=1, cpsr=p, lateTerminate=True} | not aggregated, p <- [0x93,0xd3] ]
  where standard = Row Save Other 0 1 0 0 0xf00000 0x40000000 0xd3 (LockTag 0) False Nothing False

isStock :: Role -> Bool
isStock Stock = True
isStock StockRepeat = True
isStock _ = False

slice :: Word32 -> Word32 -> B.ByteString -> Word32 -> Word32 -> B.ByteString
slice imageBase imageEnd bytes start end
  | start < imageBase || end > imageEnd || end <= start = error ("S2 slice outside image " ++ show (imageBase, imageEnd, start, end))
  | otherwise = B.take (fromIntegral (end-start)) (B.drop (fromIntegral (start-imageBase)) bytes)

replace :: Word32 -> B.ByteString -> Word32 -> B.ByteString -> B.ByteString
replace imageBase bytes address replacement = B.take offset bytes <> replacement <> B.drop (offset+B.length replacement) bytes
  where offset = fromIntegral (address-imageBase)

branch :: Word32 -> Word32 -> Word32
branch from to = 0xea000000 .|. (((to-from-8) `div` 4) .&. 0xffffff)

-- Controls contain authored instructions, not loader instruction words.
control :: Reloc -> Domain -> Role -> B.ByteString -> B.ByteString
control reloc d role bytes = case role of
  Mutant e -> patchRaw (entryOffset False e) (branch (at d (entryOffset False e)) (target d))
  Equivalent e -> case e of
    Save -> patch 0x3650 0xe3330001
    Resume -> patch 0x3684 0xe12fff1e
    NoSave -> patch 0x369c 0xe2800093
    Select -> patch 0x36c8 0xe213360f
    FirstEntry -> patch 0x3734 0xe1821001
    IrqReturn -> patch 0x3764 0xe1130003
    IrqResume -> patch 0x37d0 0xe1820000
    IrqTail -> patch 0x37d0 0xe1820000
    Doorbell -> patch 0xb04 0xe24db004
  KeepAbort -> patch 0x37cc 0xe3c00040
  OneRead -> patch 0x378c 0xe320f000
  NoBarrier -> patch 0x36f4 0xe320f000
  Revert NullOwnRegisters -> patch 0x36e0 0xe1a06006
  Revert NullUnlock -> patch 0x3714 0xe1a00000
  Revert RemoteRestart -> replace (at d 0xb00) (patch 0x3654 0xe1a00000) (at d (mapped 0x3774)) (word32le 0xe1a00000)
  _ -> bytes
  where
    mapped offset = relocOffset reloc offset
    patch offset value = replace (at d 0xb00) bytes (at d (mapped offset)) (word32le value)
    patchRaw offset value = replace (at d 0xb00) bytes (at d offset) (word32le value)

-- | The staged loader's clear-pending body, where KD4's entry branches to it.
clearPendingBody :: Image -> [(Word32, Word32)]
clearPendingBody image = [(a+0xb00, z+0xb00) | (a,z) <- Agg.branchedBody (ownedBytes image) (0x3444-0xb00)]

regions :: Image -> Role -> Row -> [CaseRegion]
regions image role row = code ++ dat
  where
    d = imageDomain image
    b = base d
    stock = stockBytes image
    own = control (imageReloc image) d role (ownedBytes image)
    raw = if isStock role then stock else own
    imageBase = if isStock role then b else at d 0xb00
    imageEnd = imageBase + fromIntegral (B.length raw)
    blocks = [(0xb00,0xb24),(0x3640,0x37dc),(0x37fc,0x3810)] ++ relocated ++ extras
    relocated = if isStock role || not aggregate then [] else mergedRelocated
    extras = if isStock role || not aggregate then [] else imageExtras image
    mergedRelocated = case relocRegions (imageReloc image) of
      [] -> []
      spans -> [(minimum (map fst spans), maximum (map snd spans))]
    aggregate = isAggregate image
    installed = if isStock role then stock else case (imageAggregate image, imageStaged image) of
      (Nothing, Nothing) -> foldl install stock blocks
      _ -> B.take 0xb00 stock <> own
    bank = case imageStaged image of
      Just staged | not (isStock role) ->
        [ mk "k10-bank" (bankStart staged) ReadExecute (bankBytes staged)
        , mk "dispatch-page" (pageAlias d) ReadWrite (B.replicate (if d==DomainA then 0x600 else 0x200) 0) ]
        ++ [mk "clear-pending" (b+a) ReadExecute (slice imageBase imageEnd raw (b+a) (b+z)) | (a,z) <- clearPendingBody image]
      _ -> []
    install bytes (a,z) = replace b bytes (b+a) (slice imageBase imageEnd raw (b+a) (b+z))
    codeSpans = [(0xb00,0xb24),(if isStock role || not aggregate then 0x252c else 0x12b4, if isStock role || not aggregate then 0x3810 else maximum (0x403c : map snd (relocRegions (imageReloc image)) ++ map snd (imageExtras image)))]
    code = case (isStock role, imageAggregate image) of
      (False, Just (_, _, carriers)) ->
        let functions = aggregateFunctions image [(0x252c,0x2554),(0x27b8,0x27d4),(0x27fc,0x2828),(0x2854,0x286c),(0x3444,0x34a4)]
            join (a,z) ((lo,hi):rest) | z == lo = (a,hi):rest
            join span' rest = span':rest
            storage = foldr join [] functions
            top = fromIntegral (B.length installed)
            cuts = sort (nub (0xb00 : top : concat [[a,z] | (a,z) <- storage]))
            executable a z = any (\(lo,hi) -> lo <= a && z <= hi) storage
            supplied a z = any (\(R.Extent (R.GuestAddress lo) (R.GuestAddress hi)) -> lo < b+z && b+a < hi) carriers
         in [mk ("code-"++show a) (b+a) (if executable a z then ReadExecute else ReadOnly) (slice b (b+top) installed (b+a) (b+z)) | (a,z) <- zip cuts (drop 1 cuts), executable a z || supplied a z]
      _ -> [mk ("code-"++show a) (b+a) ReadExecute (slice b (b+fromIntegral (B.length stock)) installed (b+a) (b+z)) | (a,z) <- codeSpans] ++ bank
    (low,high) = (context d, running d + 12)
    LockTag tag = lockTag row
    pokes = [(context d,1),(running d,task d),(running d+4,enabled row),(running d+8,selected d row),(reschedule d,0)]
    imageWords start end values = B.concat [word32le (fromMaybe 0 (lookup address values)) | address <- [start,start+4..end-4]]
    taskWords t = [(t+8,config d),(t+0xc,1 .|. (flags row `shiftL` 16)),(t+0x10,pending row),(t+0x18,savedStack d),(t+0x1c,target d),(t+0x30,discarded row)]
    frame = [(stackPointer+4*statusWord row,w) | Just w <- [savedStatus row]]
      ++ [(stackPointer+fromIntegral (4*n),if n==8 then 0x958e00 else 0xa5a50000+fromIntegral n) | n <- [0::Int .. 15]]
    dat =
      [mk "domain" low ReadWrite (imageWords low high pokes)
      ,mk "tasks" (task d) ReadWrite (imageWords (task d) (task d+0x70) (taskWords (task d) ++ taskWords (task d+0x38)))
      ,mk "configuration" (config d) ReadWrite (imageWords (config d) (config d+0x24) [(config d+4,0x12345678),(config d+8,target d),(config d+0x20,0x10002)])
      ,mk "global" (globalLock d) ReadWrite (word32le tag)
      ,mk "sentinel" (scratch d) ReadWrite (word32le 0xfeedcafe)
      ,mk "stack" stackBase ReadWrite (B.replicate (fromIntegral (stackPointer-stackBase)) 0)
      ,mk "caller-frame" stackPointer ReadWrite (imageWords stackPointer (stackPointer+0x80) frame)
      ,mk "idle-stack" (if d==DomainA then 0x9ff00 else 0x12ff00) ReadWrite (B.replicate 0x100 0)
      ,mk "target-stack" (savedStack d-0x100) ReadWrite (B.replicate 0x100 0)
      ,mk "bank-a" 0xfffb30ec Device (word32le 0)
      ,mk "bank-b" 0xfffb40ec Device (word32le 0)
      ,mk "exit" 0x958e00 ReadExecute (word32le 0xe12fff1e)
      ,mk "dispatch-target" (target d) ReadExecute (if vfp row then word32le vmovS0R0 <> word32le 0xe12fff1e else word32le 0xe12fff1e)]
      ++ [mk "delivery-stop" (at d (if d==DomainA then 0x4288 else 0x4248)) ReadExecute (word32le 0xe12fff1e) | isStock role || not aggregate]
    mk name address permission bytes = mkRegion (RegionId name) (guest address) (B.length bytes) permission bytes

-- | The interrupt frame's status word, in words above the entry stack pointer: `IrqResume` first pops R4-R11.
statusWord :: Row -> Word32
statusWord row = if entry row == IrqResume then 8 else 0

-- | The CPSR the exception return restores, from the `msr SPSR_<fields>, r0` the case stops at over an SPSR of 0.
returnedStatus :: Image -> Role -> NativeObservation -> Maybe Word32
returnedStatus image role o
  | instruction .&. 0xfff0ffff /= 0xe160f000 = Nothing
  | otherwise = Just (reg R0 o .&. sum [0xff `shiftL` (8*n) | n <- [0..3], instruction .&. (1 `shiftL` (16+n)) /= 0])
  where
    d = imageDomain image
    offset = reg Pc o - base d
    code = if isStock role then stockBytes image else control (imageReloc image) d role (ownedBytes image)
    instruction = readWordAt code (fromIntegral (if isStock role then offset else offset - 0xb00))

guest :: Word32 -> GuestAddress
guest = GuestAddress . fromIntegral

-- | `vmov s0, r0`.
vmovS0R0 :: Word32
vmovS0R0 = 0xee000a10

stop :: Image -> Role -> Domain -> Row -> Word32
stop image role d row
  | entry row==Save && selection row==Same && (isStock role || discarded row/=1) = ownedAt image role 0x3668
  | entry row `elem` [Resume,IrqResume,IrqTail], flags row .&. 4 /= 0, pending row /= 0 = at d (if d==DomainA then 0x4288 else 0x4248)
  | entry row `elem` [IrqResume,IrqTail] = ownedAt image role 0x37d4
  | entry row == IrqReturn && (enabled row==0 || (selection row==Same && discarded row/=1)) = ownedAt image role 0x37d4
  | otherwise = target d

spec :: Image -> Role -> CaseIndex -> Row -> CaseSpec
spec image role (CaseIndex index) row = CaseSpec
  { caseId = label role index
  , caseProvenance = "X-M1 1.50 S2 recovered dispatcher ABI and synthetic task/frame values"
  , caseExclusion = "No exception returns; stop before SPSR writes. Loop budgets end after one full null window."
  , caseEntry = guest (at d entryAt)
  , caseExit = guest 0x958e00
  , caseRegions = regions image role row
  , caseFunctions =
      if isStock role
        then taskFunction ++ [(guest (at d a),z-a) | (a,z) <- baseFunctions]
        else taskFunction ++ [(guest (at d a),z-a) | (a,z) <- ownedFunctions]
  , caseInitial = [(r,initial r) | r <- [R0 .. R12]] ++ [(Sp,stackPointer),(Lr,0x958e00),(Cpsr,cpsr row)]
  , caseExpectedStatus = if loops row then InstructionBudget else StopAddress
  , caseExpectedRegisters = [(R8,0xa5a50000 + if entry row `elem` [Resume,IrqResume] then 4 else 8)]
  , caseExpectedMemory = []
  , caseIgnoredMemory = []
  , caseCp14Identity = Just (if d==DomainA then 0x4003 else 0x4004)
  , caseKernel = Just (KernelCase (InstructionLimit limit) (if loops row || vfp row || (isStock role && entry row==IrqReturn && RemoteRestart `elem` trigger d row) then Nothing else Just (guest (stop image role d row))) (Just 0x80001234) (Just (cpacr row)) (Just (fpexc row)) ignored (if vfp row then taskStacks else []) Nothing Nothing)
  }
  where
    d = imageDomain image
    entryAt | lateTerminate row = if isStock role then 0x3774 else 0x3778
            | otherwise = entryOffset (isStock role) (entry row)
    -- The dispatcher's `ldr pc` enters a declared function on the target's own stack, so the runner goes on into the task.
    taskFunction = [(guest (target d),8) | vfp row]
    taskStacks = either error id (sequence
      [mkStackContext (guest stackBase) (guest stackPointer), mkStackContext (guest (savedStack d-0x100)) (guest (savedStack d))])
    initial r = case r of
      R1 -> task d
      R2 | lateTerminate row -> running d
      R4 -> if NullOwnRegisters `elem` trigger d row then 0x10 else 0x13
      R5 -> if NullOwnRegisters `elem` trigger d row then 0x10 else 0x93
      R6 -> if NullOwnRegisters `elem` trigger d row then scratch d else context d
      _ -> 0xa5a50000 + fromIntegral (fromEnum r)
    limit | not (loops row) = 500
          | not (null (trigger d row)) = 400
          | otherwise = (if isStock role then 22 else 21) + (case entry row of NoSave -> if isStock role then 9 else 7; Save -> 10; _ -> 0) + (if isStock role || null bankFunction then 0 else 20)
    ignored = [R1,R2,R3,R12,Lr,Cpsr] ++ [r | entry row `elem` [Save,NoSave,Select,IrqReturn] && not (loops row), r <- [R4,R5,R6]] ++ [Pc | loops row]
    bankFunction = [(bankStart staged - base d, bankStart staged - base d + fromIntegral (B.length (bankBytes staged))) | Just staged <- [imageStaged image]]
    ownedFunctions = case imageAggregate image of
      Just _ -> aggregateFunctions image baseFunctions
      Nothing | not (null bankFunction) -> baseFunctions ++ bankFunction ++ clearPendingBody image
      Nothing -> if isAggregate image then mergeSpans ([(entryOffset False e, entryOffset False e + 4) | e <- [minBound .. maxBound]] ++ [(relocOffset (imageReloc image) a, relocEnd (imageReloc image) z) | (a,z) <- baseFunctions] ++ imageExtras image) else baseFunctions
    mergeSpans spans = go (sortOn fst spans)
      where
        go [] = []
        go ((a,z) : rest) = let (a', z', rest') = extend a z rest in (a', z') : go rest'
        extend a z [] = (a, z, [])
        extend a z ((lo, hi) : rs) | lo < z = extend a (max z hi) rs
                                   | otherwise = (a, z, (lo, hi) : rs)
    baseFunctions = [(0xb00,0xb24),(0x3640,0x3668),(0x3668,0x3688),(if entry row==Select then entryOffset (isStock role) Select else 0x3688,0x3728),(0x3728,0x375c),(if lateTerminate row then entryAt else 0x375c,0x37a4),(if entry row==IrqTail then 0x37a8 else 0x37a4,0x37dc),(0x252c,0x2554),(0x27b8,0x27d4),(0x27fc,0x2828),(0x2854,0x286c),(0x3444,0x34a4)]
    label r n = domainLabel d ++ "-" ++ map (\c -> if c==' ' then '-' else toLower c) (show r) ++ "-" ++ show n

reg :: Register -> NativeObservation -> Word32
reg r o = fromMaybe (error ("missing register "++show r)) (M.lookup r (nativeRegisters o))

word :: String -> Int -> NativeObservation -> Word32
word name offset o = maybe (error ("missing memory "++name)) (`readWordAt` offset) (lookup (RegionId name) (nativeMemory o))

order :: NativeObservation -> [Ordered]
order o = fromMaybe (error "truncated kernel order") (nativeKernel o >>= observedOrder)

writes :: Word32 -> NativeObservation -> [Word32]
writes address o = [fromIntegral v | OrderedWrite (Write a _) (WriteValue v) <- order o, a==guest address]

expected :: Image -> Role -> Row -> NativeObservation -> Bool
expected image role row o
  | NullOwnRegisters `elem` tags = if stock then nativeStatus o==UnsupportedInstruction && reg Pc o==at d 0x3704 && word "sentinel" 0 o==1 else nativeStatus o==InstructionBudget && word "sentinel" 0 o==0xfeedcafe && reg Cpsr o .&. 0x1f==0x13 && 1 `elem` writes (context d) o
  | NullUnlock `elem` tags = nativeStatus o==InstructionBudget && if stock then word "global" 0 o==localTag d else word "global" 0 o==0 && writes (globalLock d) o==[0] && barrierBeforeUnlock
  | vfp row = nativeStatus o==UnsupportedInstruction && reg Pc o==target d && reg Sp o==savedStack d && (nativeKernel o >>= observedTpidrurw)==Just 0x10002 && (nativeKernel o >>= observedFpexc)==Just 0
  | Just saved' <- savedStatus row = nativeStatus o==StopAddress && reg Pc o==stop image role d row
      && returnedStatus image role o == Just ((saved' .&. 0xf00000bf) .|. (cpsr row .&. 0x40))
  | lateTerminate row = nativeStatus o==StopAddress && restarts
  | RemoteRestart `elem` tags = if stock then if entry row==Save then nativeStatus o==StopAddress && reg Pc o==stop image role d row && word "tasks" 0x1c o==at d 0x3668 else nativeStatus o==UnsupportedInstruction && reg Pc o==at d 0x37d4 else nativeStatus o==StopAddress && restarts
  | otherwise = ordinary
  where
    d=imageDomain image
    stock=isStock role
    tags=trigger d row
    restarts=reg Pc o==target d && reg Sp o==savedStack d && word "tasks" 0x18 o==savedStack d && word "tasks" 0x1c o==target d
    barrierBeforeUnlock = case break isUnlock (order o) of (before,_:_) -> OrderedBarrier Dmb `elem` before && 1 `elem` writes (context d) o; _ -> False
    isUnlock (OrderedWrite (Write a _) (WriteValue 0)) = a==guest (globalLock d)
    isUnlock _ = False
    ordinary
      | loops row = nativeStatus o==InstructionBudget && (stock || OrderedBarrier Isb `elem` order o) && word "global" 0 o==let LockTag t=lockTag row in t
      | entry row==Doorbell = nativeStatus o==Returned && word "domain" (fromIntegral (reschedule d-context d)) o==1 && word (if d==DomainA then "bank-a" else "bank-b") 0 o==0x1000000
      | entry row==Resume = if flags row .&. 4 /=0 && pending row/=0 then nativeStatus o==StopAddress else nativeStatus o==Returned
      | otherwise = nativeStatus o==StopAddress && reg Pc o==stop image role d row && systemHolds && frameHolds
    systemHolds
      | entry row `elem` [Save,NoSave,Select] || (entry row==IrqReturn && enabled row/=0 && selection row/=Same) =
          (nativeKernel o >>= observedTpidrurw)==Just 0x10002 && (nativeKernel o >>= observedFpexc)==Just (if cpacr row .&. 0xf00000/=0 then 0 else fpexc row) && reg Sp o==(if entry row==Save && selection row==Same then stackPointer-36 else savedStack d)
      | entry row==FirstEntry = reg R0 o==0x12345678 && reg Lr o==at d (if d==DomainA then 0x53f0 else 0x53b0) && word "tasks" 0x30 o==0 && reg Cpsr o .&. 0x1ff==0x53
      | otherwise = True
    frameHolds
      | entry row==Save && discarded row/=1 = saved 36 0x3668
      | entry row==IrqReturn && enabled row/=0 && selection row==Other && discarded row/=1 = saved 32 0x37a4
      | otherwise = True
    saved bytes resume =
      word "tasks" 0x18 o==stackPointer-bytes && word "tasks" 0x1c o==ownedAt image role resume
      && and [word "stack" (fromIntegral (stackPointer-stackBase-bytes+4*n)) o==value | (n,value)<-zip [0..] values]
      where values = [0x13,0x93,context d] ++ [0xa5a50000+n | n<-[7..11]] ++ [0x958e00 | bytes==36]

optional :: [String] -> String -> IO (Maybe String)
optional args name = case dropWhile (/= name) args of
  _ : value : _ -> pure (Just value)
  _ -> pure Nothing

main :: IO ()
main = do
  args <- getArgs
  let input name = required args name >>= canonicalizePath
  runner <- input "--runner"
  let aggregateFlags = ["--aggregate-" ++ domain ++ "-" ++ kind | domain <- ["a","b"], kind <- ["bin","symbols","placements"]] ++ ["--aggregate-carriers"]
      aggregateMode = any (`elem` args) aggregateFlags
  when aggregateMode $ unless (all (`elem` args) aggregateFlags) (fail "aggregate inputs must be supplied together")
  let stagedMode = "--staged-a" `elem` args
  paths <- mapM input (["--loader-a","--loader-b"] ++ if stagedMode then [] else if aggregateMode then aggregateFlags else ["--owned-a","--owned-b","--symbols-a","--symbols-b"])
  work <- required args "--work" >>= makeAbsolute
  summary <- required args "--summary" >>= makeAbsolute
  cacheFlag <- optional args "--cache-root"
  lookupEnv "BUILD_WORKSPACE_DIRECTORY" >>= mapM_ setCurrentDirectory
  cache <- maybe (pure defaultNativeCacheRoot) makeAbsolute cacheFlag
  forM_ [work,summary] $ \p -> doesPathExist p >>= \exists -> when exists (fail (p++" already exists"))
  stagedFlag <- optional args "--staged-a"
  staged <- case stagedFlag of
    Nothing -> pure Nothing
    Just ffbootPath -> do
      symbolsPath <- required args "--staged-a-symbols" >>= canonicalizePath
      ffboot <- canonicalizePath ffbootPath >>= B.readFile
      symbols <- parsePlatformSymbols symbolsPath
      Agg.BankImage low body <- either fail pure . Agg.stagedBank ffboot =<< B.readFile symbolsPath
      let bank = StagedBank low body
      pure (Just (ffboot, symbols, bank))
  images <- case staged of
   Just (ffboot, symbols, bank) -> case paths of
    la : lb : _ -> do
      side <- either fail pure (Agg.stagedSide args)
      let (d, path) = if side == Agg.stagedSideB then (DomainB, lb) else (DomainA, la)
      loader <- B.readFile path
      unless (sha256Hex (sha256 loader)==loaderSha256 d) (fail "not pinned X-M1 1.50 loader")
      let stagedLoader = B.take (B.length loader) (B.drop (fromIntegral (base d)) ffboot)
      pure [Image d loader (B.drop 0xb00 stagedLoader) (relocation d symbols) [] Nothing (Just bank)]
    _ -> fail "input arity"
   Nothing -> if aggregateMode then case paths of
    [la,lb,oa,sa,pa,ob,sb,pb,carrierPath] -> do
      union <- B.readFile carrierPath >>= either (fail . show) pure . Union.parseUnion
      forM [(DomainA,la,oa,sa,pa),(DomainB,lb,ob,sb,pb)] $ \(d,l,p,s,placementPath) -> do
        loader <- B.readFile l
        unless (sha256Hex (sha256 loader)==loaderSha256 d) (fail "not pinned X-M1 1.50 loader")
        bin <- B.readFile p
        symbols <- B.readFile s >>= either fail pure . Agg.parseAggregateSymbols
        placements <- B.readFile placementPath >>= either fail pure . Agg.parsePlacements
        payload <- either fail pure (Agg.aggregateImage symbols bin)
        let carrierMap = Union.domainMap union d
            carriers = map Union.carrierExtent (Union.mapCarriers carrierMap)
            inside address size = any (\(R.Extent (R.GuestAddress lo) (R.GuestAddress hi)) -> lo <= address && toInteger address + toInteger size <= toInteger hi) carriers
        forM_ symbols $ \symbol -> unless (inside (Agg.symbolAddress symbol) (Agg.symbolSize symbol)) (fail ("symbol outside carrier: " ++ Agg.symbolName symbol))
        forM_ placements $ \placement -> when (Agg.placementBytes placement > 0) $ unless (inside (Agg.placementAddress placement) (Agg.placementBytes placement)) (fail "placement outside carrier")
        forM_ (Union.mapEntries carrierMap) $ \e -> do
          _ <- either fail pure (Union.resolveEntryTarget payload symbols placements e)
          pure ()
        forM_ carriers $ \(R.Extent (R.GuestAddress lo) (R.GuestAddress hi)) -> either fail (const (pure ())) (Agg.sliceAggregate payload lo (hi-lo))
        let top = Agg.imageBase payload + fromIntegral (B.length bin)
            padded = loader <> B.replicate (max 0 (fromIntegral (top-base d)-B.length loader)) 0
            install bytes (R.Extent (R.GuestAddress lo) (R.GuestAddress hi)) = replace (base d) bytes lo (either error id (Agg.sliceAggregate payload lo (hi-lo)))
            installed = foldl install padded carriers
            symbolMap = M.fromList [(Agg.symbolName symbol,(Agg.symbolAddress symbol,Agg.symbolSize symbol)) | symbol <- symbols]
        unless (Agg.imageBase payload == at d 0xb00) (fail "aggregate effective slice has wrong base")
        pure (Image d loader (B.take (fromIntegral (top-at d 0xb00)) (B.drop 0xb00 installed)) (relocation d symbolMap) [] (Just (symbols,placements,carriers)) Nothing)
    _ -> fail "aggregate input arity"
    else case paths of
      [la,lb,oa,ob,sa,sb] -> forM [(DomainA,la,oa,sa),(DomainB,lb,ob,sb)] $ \(d,l,p,s) -> do
        loader <- B.readFile l
        owned <- B.readFile p
        symbols <- parsePlatformSymbols s
        unless (sha256Hex (sha256 loader)==loaderSha256 d) (fail "not pinned X-M1 1.50 loader")
        unless (B.length owned > 0x1000) (fail "owned image is too small")
        pure (Image d loader owned (relocation d symbols) (extraRegions symbols d) Nothing Nothing)
      _ -> fail "input arity"
  createDirectoryIfMissing True work
  reports <- forM images $ \image -> do
    let d=imageDomain image
        grid=zip (map CaseIndex [0..]) (rows (isJust (imageStaged image)) (isJust (imageAggregate image)) d)
        indexed=if "--sample" `elem` args then concat [take 3 [pair | pair@(_,row)<-grid,entry row==e] | e<-[minBound..maxBound]] ++ concat [take 1 [pair | pair@(_,row)<-grid,r `elem` trigger d row] | r<-[NullOwnRegisters,NullUnlock,RemoteRestart]] else grid
        roles=[Stock,Owned,StockRepeat] ++ map Equivalent [minBound..maxBound] ++ map Mutant [minBound..maxBound] ++ map Revert [NullOwnRegisters,NullUnlock,RemoteRestart] ++ [KeepAbort,OneRead,NoBarrier]
        applicable role row = case role of Equivalent e -> entry row==e; Mutant e -> entry row==e; Revert r -> r `elem` trigger d row; KeepAbort -> isJust (savedStatus row); OneRead -> lateTerminate row; NoBarrier -> loops row; _ -> True
        groups=[(role,[(key,row,s) | (key,row)<-indexed, applicable role row, let s=spec image role key row]) | role<-roles]
        directory=work </> domainLabel d
    outcomes <- fmap concat . forM groups $ \(role,descriptions) ->
      forM (zip [0 :: Int ..] (chunks descriptions)) $ \(index,chunk) -> do
        batch <- writeBatch (directory </> show role </> show index) [description | (_,_,description) <- chunk]
        (reuse,raw) <- cachedObservedBatch cache runner batch
        let observed = M.fromList [(caseIdText ident, observation) | (ident,observation) <- raw]
            judged = [(caseId description, maybe False (expected image role row) (M.lookup (caseId description) observed)) | (_,row,description) <- chunk]
            notes = [(caseId description, maybe "missing" (\o -> show (nativeStatus o) ++ " pc=" ++ maybe "?" (\v -> "0x" ++ showHex v "") (M.lookup Pc (nativeRegisters o))) (M.lookup (caseId description) observed)) | (_,_,description) <- chunk]
        _ <- evaluate (B.length (encodeCanonical (object ["cases" .= [object ["id" .= ident,"holds" .= ok] | (ident,ok) <- judged]])))
        pure (show role,reuse,judged,notes)
    let observations = M.fromList [result | (_,_,judged,_) <- outcomes, result <- judged]
        observedNotes = M.fromList [entryNote | (_,_,_,notes) <- outcomes, entryNote <- notes]
        note role key row = M.findWithDefault "missing" (caseId (spec image role key row)) observedNotes
        matches role key row = M.findWithDefault False (caseId (spec image role key row)) observations
        stockHolds=and [matches Stock key row | (key,row)<-indexed]
        checks=[(key,row,matches Owned key row) | (key,row)<-indexed]
        controls=[(show role,case role of Mutant _ -> any (\(key,row)->not (matches role key row)) chosen; Revert _ -> any (\(key,row)->not (matches role key row)) chosen; control' | control' `elem` [KeepAbort,OneRead,NoBarrier] -> any (\(key,row)->not (matches role key row)) chosen; _ -> all (\(key,row)->matches role key row) chosen) | role<-drop 2 roles, let chosen=filter (applicable role . snd) indexed]
        failures=[object ["case" .= show key,"row" .= show row,"tags" .= map redesignId (trigger d row),"stock_expected" .= matches Stock key row,"owned_expected" .= ok,"stock_observed" .= note Stock key row,"owned_observed" .= note Owned key row] | (key,row,ok)<-checks, not ok || not (matches Stock key row)]
        holds=stockHolds && all (\(_,_,ok)->ok) checks && all snd controls
        report=object ["domain" .= domainLabel d,"cases" .= length indexed,"untagged" .= length [() | (_,r)<-indexed,null (trigger d r)],"expected_differences" .= [object ["id" .= redesignId r,"count" .= length [() | (_,row)<-indexed,r `elem` trigger d row]] | r<-[NullOwnRegisters,NullUnlock,RemoteRestart]],"stock_holds" .= stockHolds,"owned_holds" .= all (\(_,_,ok)->ok) checks,"controls" .= [object ["name" .= name,"holds" .= ok] | (name,ok)<-controls],"batch_reuse" .= [object ["role" .= label,"reuse" .= show reuse] | (label,reuse,_,_)<-outcomes],"failures" .= failures,"holds" .= holds]
    when holds (removeDirectoryRecursive directory)
    pure (holds,report)
  createDirectoryIfMissing True (takeDirectory summary)
  runnerBytes <- B.readFile runner
  B.writeFile summary (encodeCanonical (object ["schema" .= (1::Int),"runner_sha256" .= sha256Hex (sha256 runnerBytes),"inputs" .= [object ["domain" .= domainLabel (imageDomain image),"loader_sha256" .= sha256Hex (sha256 (stockBytes image)),"owned_sha256" .= sha256Hex (sha256 (ownedBytes image))] | image<-images],"domains" .= map snd reports,"holds" .= all fst reports]))
  unless (all fst reports) exitFailure
