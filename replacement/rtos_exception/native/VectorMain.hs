{-# LANGUAGE OverloadedStrings #-}
-- | vector-oracle RUNNER LOADER_A LOADER_B IMAGE_4 VECTORS_A VECTORS_B WAIT_BANK CORE1_BANK WAIT_SYMBOLS WORK RESULT
--
-- KD4c's Rust half against the pinned loaders. VECTORS_x is a link's path without its extension: `-entries.bin`,
-- `-bodies.bin` and `.symbols`. `xm1_vector_open` runs against stock `+0x258` up to the unmask at `+0x2c8`,
-- `xm1_vector_close` against stock `+0x2f0` up to the frame's restore or the scheduler, the FIQ hook against stock
-- `+0xd70`, the slot switch against its rule, and the job for core 1 against image 4's `cpu_submit_async`. The other core's release is the tick timer's store at a declared wrap.
-- The interrupt entry's own words, which change mode, are compared with stock's as words.
module Main (main) where

import Control.Monad (unless)
import Data.Aeson (object, (.=))
import Data.Bits (shiftL, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import qualified Data.ByteString.Lazy as L
import Data.Char (toLower)
import Data.List (sortOn)
import qualified Data.Map.Strict as M
import Data.Maybe (fromMaybe)
import Data.Word (Word32)
import Emulation.NativeObservation
import Emulation.OwnedCase
import FujiAF.JSON (encodeCanonical)
import Numeric (readHex)
import System.Directory (createDirectoryIfMissing)
import System.Environment (getArgs)
import System.Exit (die, exitFailure)
import System.FilePath ((</>))

data Domain = A | B deriving (Eq, Show, Enum, Bounded)

data Images = Images
  { loaders :: M.Map String B.ByteString
  , linked :: M.Map String (B.ByteString, B.ByteString, M.Map String (Word32, Word32))
  , waitBank :: B.ByteString
  , core1Bank :: B.ByteString
  , image4 :: B.ByteString
  }

data Release = Held | FreedAt Int deriving (Eq, Show)

-- | How the case leaves an interrupt: stock's path and the `ExitClass` the owned close returns.
data Leaving = Nested | Dispatch | OuterReturn deriving (Eq, Show)

data Refusal = Taken | WrongCore | InInterrupt | OtherBody Word32 deriving (Eq, Show)

data Row
  = Open {openHeld :: Word32, openRelease :: Release, openDepth :: Word32, openVector :: Word32, openLast :: Word32, openOwner :: Word32}
  | Close {closeLeaving :: Leaving, closeDepth :: Word32, closeLast :: Word32, closeLevel :: Word32}
  | FiqHook {fiqInstalled :: Bool}
  | Switch {switchRefusal :: Refusal, switchCpsr :: Word32}
  -- | The journal's hook in loader A: the step word, core 1's stage word, whether core 0's switch is refused, and what
  -- image 4 answers when the hook hands core 1 its job.
  | AfterWrite {afterGeneration :: Word32, afterStep :: Word32, afterSecondary :: Word32, afterRefused :: Bool, afterWorkers :: Workers}
  deriving (Eq, Show)

-- | Core 1's workers: all free, the first taken, no permit in time, a permit without a free slot, and a refused message.
data Workers = Free | FirstTaken | NoPermit | NoSlot | SendRefused deriving (Eq, Show)

data Role = Stock | Owned deriving (Eq, Show)

base, ram :: Domain -> Word32
base A = 0x40000
base B = 0xd0000
ram A = 0
ram B = 0x8ffc0

nesting, reschedule, table, active, fiqCell, ownTag, otherTag, identity, slotBase, stageWord :: Domain -> Word32
nesting d = 0x400545a4 + ram d
reschedule d = 0x400546d8 + ram d
table d = 0x400538fc + ram d
active d = 0x40054500 + ram d
fiqCell d = 0x4004f110 + if d == A then 0 else 0x8ffc0
ownTag d = if d == A then 0x11 else 0x12
otherTag d = if d == A then 0x12 else 0x11
identity d = if d == A then 0x4003 else 0x4004
slotBase d = if d == A then 0 else 0xffff0000
stageWord d = if d == A then 0x40b206d8 else 0x40b206dc

globalLock, stackTop, exitAt, witness, lampPort, hookAt, handlerAt, frameAt :: Word32
globalLock = 0x400c0804
stackTop = 0x00985000
exitAt = 0x00981000
witness = 0x40b20600
lampPort = 0xfff893c0
hookAt = 0x00982000
handlerAt = 0x00123458
frameAt = 0x00984f80

readsPerWrap, timerReload, timerStep :: Int
readsPerWrap = 8
timerReload = 30000
timerStep = timerReload `div` readsPerWrap

first' :: Word32
first' = 0x100

-- | Slot offset, stock body and the owned symbol, in store order.
slots :: [(Word32, Word32, String)]
slots = [(0x24, 0x100, "undefined"), (0x28, 0x1b4, "svc"), (0x34, 0x168, "reserved"), (0x3c, 0x184, "fiq"), (0x38, 0x204, "irq")]

ga :: Word32 -> GuestAddress
ga = GuestAddress . fromIntegral

le :: [Word32] -> B.ByteString
le = B.concat . map word32le

poke :: Word32 -> Int -> [(Word32, Word32)] -> B.ByteString
poke at size values = foldl one (B.replicate size 0) values
  where
    one bytes (address, value)
      | address >= at && fromIntegral (address - at) + 4 <= size =
          let offset = fromIntegral (address - at) in B.take offset bytes <> word32le value <> B.drop (offset + 4) bytes
      | otherwise = bytes

symbolOf :: Images -> Domain -> String -> (Word32, Word32)
symbolOf images d name = let (_, _, symbols) = linked images M.! show d in symbols M.! ("xm1_vector_" ++ name)

-- | Mutants substitute one word of the owned bodies.
type Substitution = Maybe (String, Word32, Word32)

ownedRuns :: Images -> Domain -> Substitution -> [(Word32, B.ByteString)]
ownedRuns images d change = [(at, maybe run (apply at run) change) | (at, run) <- [(fst (symbolOf images d "irq"), entries), (fst (symbolOf images d "open"), bodies)]]
  where
    (entries, bodies, _) = linked images M.! show d
    apply start run (name, old, new)
      | at < start || at >= start + fromIntegral (B.length run) = run
      | otherwise = case [offset | offset <- [low, low + 4 .. low + fromIntegral size - 4], readWordAt run offset == old] of
          [offset] -> B.take offset run <> word32le new <> B.drop (offset + 4) run
          found -> error (name ++ ": " ++ show (length found) ++ " words to replace")
      where
        (at, size) = symbolOf images d name
        low = fromIntegral (at - start)

spec :: Images -> Domain -> Role -> Substitution -> String -> Row -> CaseSpec
spec images d role change label row =
  CaseSpec
    { caseId = label
    , caseProvenance = "X-M1 1.50 loaders, KD4c's vector bodies and the witness's called wait"
    , caseExclusion = "The frames, mode switches and exception return in vectors.S; the other core is the timer's declared store."
    , caseEntry = ga entry
    , caseExit = ga exitAt
    , caseRegions =
        [ mkRegion (RegionId "loader") (ga (base d)) (B.length loader) ReadExecute loader
        , mkRegion (RegionId "wait-bank") (ga (fst wait)) (B.length (snd wait)) ReadExecute (snd wait)
        , mkRegion (RegionId "bank-stack") (ga 0xb29c00) 0x400 ReadWrite (B.replicate 0x400 0)
        , mkRegion (RegionId "exit") (ga exitAt) 4 ReadExecute (le [0xe12fff1e])
        , mkRegion (RegionId "hook") (ga hookAt) 0x14 ReadExecute (le [0xe59f1008, 0xe5810000, 0xe12fff1e, 0xe320f000, hookCell])
        , mkRegion (RegionId "hook-cell") (ga hookCell) 4 ReadWrite (le [0])
        , mkRegion (RegionId "send-cell") (ga sendCell) 0x28 ReadWrite (B.replicate 0x28 0)
        , mkRegion (RegionId "permit-cell") (ga permitCell) 12 ReadWrite (B.replicate 12 0)
        , withCountingTimer timerStep timerReload releases (mkRegion (RegionId "tick-timer") (ga 0xfff91000) 12 ReadOnly (le [0, fromIntegral timerReload, 0x23]))
        , mkRegion (RegionId "global-lock") (ga 0x400c0800) 0x10 ReadWrite (le [0, lockWord, 0, 0])
        , mkRegion (RegionId "kernel") (ga (table d)) 0xf00 ReadWrite (poke (table d) 0xf00 kernelWords)
        , mkRegion (RegionId "log-flag") (ga (0x4004f25c + ram d)) 4 ReadOnly (le [0])
        , mkRegion (RegionId "records-a") (ga 0x4004f100) 0x60 ReadWrite (poke 0x4004f100 0x60 hooks)
        , mkRegion (RegionId "records-b") (ga 0x400df0c0) 0x60 ReadWrite (poke 0x400df0c0 0x60 hooks)
        , mkRegion (RegionId "controller") (ga 0xfffb3000) 0x2000 Device (poke 0xfffb3000 0x2000 controllerWords)
        , mkRegion (RegionId "lamp") (ga lampPort) 4 ReadWrite (le [0])
        , mkRegion (RegionId "witness") (ga witness) 0x200 ReadWrite (poke witness 0x200 blockWords)
        , mkRegion (RegionId "stack") (ga (stackTop - 0x200)) 0x200 ReadWrite (poke (stackTop - 0x200) 0x200 stackWords)
        , mkRegion (RegionId "slots") (ga (slotBase d)) 0x80 ReadWrite (poke (slotBase d) 0x80 slotWords)
        ]
          ++ [mkRegion (RegionId "locks-b") (ga 0x400e4580) 8 ReadOnly (le [0, 0]) | d == A]
          ++ concat [ [ mkRegion (RegionId "workers") (ga workersAt) 100 ReadWrite (le (workerSlots workers))
                      , mkRegion (RegionId "image-4-submit") (ga submitAsync) 0x15c ReadExecute (fromImage4 submitAsync 0x15c)
                      , mkRegion (RegionId "image-4-complete") (ga completeAt) 0x4c ReadExecute (fromImage4 completeAt 0x4c) ]
                      ++ [mkRegion (RegionId ("image-4-" ++ hexWord32 at)) (ga at) (4 * length code) ReadExecute (le code) | (at, code) <- standIns workers]
                    | AfterWrite {afterWorkers = workers} <- [row] ]
    , caseFunctions = [(ga start, end - start) | (start, end) <- sortOn fst functions]
    , caseInitial = initial
    , caseExpectedStatus = if role == Stock && stops then StopAddress else if ends row then Returned else InstructionBudget
    , caseExpectedRegisters = [(register, seed register) | register <- [R4 .. R11]]
    , caseExpectedMemory = []
    , caseIgnoredMemory = []
    , caseCp14Identity = Just (if row `refusedAs` WrongCore then identity (other d) else identity d)
    , caseKernel = Just (KernelCase (InstructionLimit 300000) (if role == Stock && stops then Just (ga stop) else Nothing) (Just 0x1234) Nothing Nothing [] contexts Nothing (Just (ProvenanceRows 131072)))
    }
  where
    -- Each core's vector calls the wait over its own core's bank.
    wait = if d == A then (0xb28000, waitBank images) else (0xb2a000, core1Bank images)
    fromImage4 at size = B.take size (B.drop (fromIntegral (at - 0x61c400)) (image4 images))
    pinned = loaders images M.! show d
    loader = case role of
      Stock -> pinned
      Owned -> foldl (\bytes (at, new) -> let o = fromIntegral (at - base d) in B.take o bytes <> new <> B.drop (o + B.length new) bytes) pinned (ownedRuns images d change)
    owned name = fst (symbolOf images d name)
    stops = case row of
      FiqHook _ -> False
      AfterWrite {} -> False
      _ -> True
    (entry, stop) = case (row, role) of
      (Open {}, Stock) -> (base d + 0x258, base d + 0x2c8)
      (Close {}, Stock) -> (base d + 0x2f0, if closeLeaving row == Dispatch then base d + 0x375c else base d + 0x34c)
      (FiqHook _, Stock) -> (base d + 0xd70, 0)
      (Open {}, Owned) -> (owned "open", 0)
      (Close {}, Owned) -> (owned "close", 0)
      (FiqHook _, Owned) -> (owned "fiq_hook", 0)
      (Switch {}, _) -> (owned "switch", 0)
      (AfterWrite {}, Stock) -> (submitAsync, 0)
      (AfterWrite {}, Owned) -> (owned "after_write", 0)
    releases = case row of
      Open {openRelease = FreedAt wrap, openHeld = held} | held /= 0 && held /= ownTag d -> [TimerStore wrap (ga globalLock) 0]
      _ -> []
    -- Stock's loop reads no timer, so stock runs with a foreign word already free.
    lockWord = case row of
      Open {} | role == Stock && openHeld row /= ownTag d -> 0
              | otherwise -> openHeld row
      Close {} -> ownTag d
      _ -> 0
    depth = case row of
      Open {} -> openDepth row
      Close {} -> closeDepth row
      Switch {switchRefusal = InInterrupt} -> 1
      _ -> 0
    kernelWords =
      [ (nesting d, depth), (reschedule d, case row of { Close {closeLeaving = OuterReturn} -> 0; Close {} -> 1; _ -> 0 })
      , (table d + 32 * 24, handlerAt), (table d + 32 * 24 + 8, 1) ]
        ++ [(active d + 8 * slot + 4, 0xffffffff) | slot <- [0 .. 15]]
        ++ [(0x40054760, 0x4005ff0c + 27 * 56) | d == A]
    hooks = [(fiqCell d, if row == FiqHook True then hookAt else 0)]
    controllerWords = concat [[(bank + 0x200, case row of { Open {} -> openVector row; _ -> 0 }), (bank + 0x1c0, 0x77), (bank + 0x234, 1)] | bank <- [0xfffb3000, 0xfffb4000]]
    blockWords = [(witness, 0x314e5457), (witness + 0x08, 1), (witness + 0x18, level), (witness + 0x34, owner), (stageWord d, lastStage row)]
      ++ [pair | AfterWrite {afterStep = step, afterSecondary = word} <- [row], pair <- [(witness + 0xd4, step), (stageWord B, word)]]
    (level, owner) = case row of
      Open {} -> (1, openOwner row)
      Close {} -> (closeLevel row, 0)
      _ -> (1, 0)
    stackWords = [(stackTop - 0x10, case row of { AfterWrite {} -> 0; _ -> frameAt }), (frameAt + 0x3c, 0x00abcdef)]
    slotWords = [(slotBase d + offset, case row of { Switch {switchRefusal = OtherBody at} | at == offset -> 0x1234; AfterWrite {afterRefused = True} | offset == 0x38 -> 0x1234; _ -> base d + body }) | (offset, body, _) <- slots]
    functions =
      [(base d + a, base d + z) | (a, z) <- [(0x258, 0x2f0), (0x2f0, 0x368), (0xd50, 0xd60), (0xd60, 0xd70), (0xd70, 0xd98), (0x1668, 0x16f0), (0x27b8, 0x27d4), (0x27d4, 0x27fc), (0x27fc, 0x2828), (0x2828, 0x2830), (0x2854, 0x286c), (0x30a8, 0x31d8), (0x31d8, 0x32f8), (0x375c, 0x3760)]]
        ++ [(at, at + size) | role == Owned, name <- ["fiq_hook", "open", "close", "switch"] ++ ["after_write" | d == A], let (at, size) = symbolOf images d name]
        ++ [(fst wait, fst wait + fromIntegral (B.length (snd wait))), (hookAt, hookAt + 12)]
        ++ [span' | AfterWrite {afterWorkers = workers} <- [row], span' <- (submitAsync, submitAsync + 0x158) : (completeAt, completeAt + 0x4c) : [(at, at + 4 * fromIntegral (length code)) | (at, code) <- standIns workers]]
    contexts = either error id (mapM (uncurry mkStackContext) [(ga (stackTop - 0x200), ga stackTop), (ga 0xb29c00, ga 0xb29e00)])
    initial = [(register, M.findWithDefault (seed register) register arguments) | register <- [R0 .. R12]]
      ++ [(Sp, stackTop - 0x10), (Lr, exitAt), (Cpsr, case row of { Switch {} -> switchCpsr row; AfterWrite {} -> 0x13; _ -> 0xd3 })]
    arguments = M.fromList ([pair | FiqHook _ <- [row], pair <- [(R0, 7), (R1, frameAt)]] ++ [pair | AfterWrite {afterGeneration = generation} <- [row], pair <- if role == Stock then [(R0, 1), (R1, 0), (R2, fst (symbolOf images B "switch")), (R3, 0)] else [(R0, generation)]])

hookCell, sendCell, permitCell, workersAt, submitAsync, completeAt :: Word32
hookCell = 0x00983000
sendCell = 0x00983100
permitCell = 0x00983200
workersAt = 0x4089e9f8
submitAsync = 0x6b0ae0
completeAt = 0x6b0650

-- | Image 4's entries the job uses, as stand-ins: the permit's wait, signal and timeout are kept in `permitCell`, the critical pair
-- returns, the task is 28, and send keeps its channel, request and job in `sendCell`.
standIns :: Workers -> [(Word32, [Word32])]
standIns workers =
  [ (0x724b68, [0xe59f200c, 0xe5820000, 0xe5821008, 0xe59f0004, 0xe12fff1e, permitCell, if workers == NoPermit then 0xffffffce else 0])
  , (0x724c00, [0xe59f2008, 0xe5820004, 0xe3a00000, 0xe12fff1e, permitCell])
  , (0x7235d8, [0xe12fff1e]), (0x7236b0, [0xe12fff1e])
  , (0x723cb8, [0xe3a0001c, 0xe12fff1e])
  , (0x72503c, [0xe92d4010, 0xe59fc034, 0xe58c0000, 0xe8910015, 0xe58c0004, 0xe58c2008, 0xe3a03000, 0xe7940003, 0xe28c100c, 0xe7810003
      , 0xe2833004, 0xe353001c, 0x1afffff9, 0xe59f0000, 0xe8bd8010, if workers == SendRefused then 0xffffffc4 else 0, sendCell]) ]

-- | The slots of `0x89e9f8`: channel, core, result, state, task. Workers 0 to 2 are core 1's.
workerSlots :: Workers -> [Word32]
workerSlots workers = concat [[0x58 + n, if n < 3 then 1 else 0, 0, if taken n then 1 else 0, 0] | n <- [0 .. 4]]
  where
    taken n = case workers of { NoSlot -> n < 3; FirstTaken -> n == 0; _ -> False }

seed :: Register -> Word32
seed register = 0xa5a50000 + fromIntegral (fromEnum register)

other :: Domain -> Domain
other A = B
other B = A

refusedAs :: Row -> Refusal -> Bool
refusedAs row refusal = case row of
  Switch {switchRefusal = found} -> found == refusal
  _ -> False

ends :: Row -> Bool
ends row = case row of
  Open {openRelease = Held, openHeld = held} -> held == 0 || openLast row == ownHeld
  _ -> True

-- | Marks a held row whose tag is the core's own, which is not a wait.
ownHeld :: Word32
ownHeld = 0x34

lastStage :: Row -> Word32
lastStage row = case row of
  Open {} -> openLast row
  Close {} -> closeLast row
  _ -> 0

rows :: Domain -> [(String, Row)]
rows d =
  [ ("open-free", Open 0 Held 1 handlerAt 0x14 0)
  , ("open-first", Open 0 Held 1 handlerAt first' 0)
  , ("open-first-lamp-owned", Open 0 Held 1 handlerAt first' 1)
  , ("open-no-handler", Open 0 Held 1 0 0x14 0)
  , ("open-null-handler", Open 0 Held 1 (base d + 0x2840) 0x14 0)
  , ("open-nested", Open (ownTag d) Held 2 handlerAt ownHeld 0)
  , ("open-deep", Open (ownTag d) Held 20 handlerAt ownHeld 0)
  ]
    ++ [ ("open-held-" ++ hexWord32 tag ++ "-" ++ name, Open tag release 1 handlerAt 0x14 0)
       | tag <- [otherTag d, 0x10 + otherTag d]
       , (name, release) <- [("freed-3", FreedAt 3), ("freed-199", FreedAt 199), ("freed-230", FreedAt 230), ("kept", Held)]
       -- What core 1 does past the limit is in `witness-core1-oracle`.
       , d == A || release `elem` [FreedAt 3, FreedAt 199] ]
    ++ [ ("close-" ++ show leaving ++ "-" ++ name, Close leaving depth lastWord level)
       | (leaving, depth) <- [(OuterReturn, 1), (Dispatch, 1), (Nested, 2)]
       , (name, lastWord, level) <- [("later", 0x12, 1), ("first", first' .|. 0x12, 1), ("first-dark", first' .|. 0x12, 0)] ]
    ++ [("fiq-hook", FiqHook True), ("fiq-no-hook", FiqHook False)]
    ++ [("switch-" ++ hexWord32 cpsr, Switch Taken cpsr) | cpsr <- [0x13, 0x53, 0x93, 0xd3]]
    ++ [("switch-wrong-core", Switch WrongCore 0x13), ("switch-in-interrupt", Switch InInterrupt 0x53)]
    ++ [("switch-other-body-" ++ name, Switch (OtherBody offset) 0x53) | (offset, _, name) <- slots]
    ++ [ ("after-write-" ++ name, AfterWrite generation step word refused workers) | d == A, (name, generation, step, word, refused, workers) <-
           [ ("2", 2, 1, 0, False, Free), ("2-first-worker-taken", 2, 1, 0, False, FirstTaken), ("2-no-permit", 2, 1, 0, False, NoPermit)
           , ("2-no-slot", 2, 1, 0, False, NoSlot), ("2-send-refused", 2, 1, 0, False, SendRefused)
           , ("2-again", 2, 2, 0, False, Free), ("2-unarmed", 2, 0, 0, False, Free)
           , ("3", 3, 2, 0x14, False, Free), ("3-again", 3, 3, 0x14, False, Free), ("3-job-not-ended", 3, 2, 0, False, Free)
           , ("3-core-1-took-none", 3, 2, first', False, Free), ("3-core-1-in-its-first", 3, 2, first' .|. 0x12, False, Free)
           , ("3-core-1-unreached", 3, 4, 0, False, Free), ("3-refused", 3, 2, 0x14, True, Free), ("3-without-2", 3, 1, 0x14, False, Free)
           , ("4", 4, 2, 0x14, False, Free), ("5", 5, 3, 0x14, False, Free) ] ]

-- | Name, body, the word in A's and in B's link, its replacement in each, and the row that must fail.
mutants :: [(String, String, (Word32, Word32), (Word32, Word32), String)]
mutants =
  [ ("wrong-tag", "open", (0x03004011, 0xe3a04012), (0x03004012, 0xe3a04011), "open-free")
  , same "claim-unnoted" "open" 0xe3870002 0xe3870001 "open-free"
  , ("wait-skipped", "open", (0xeb2b7e85, 0xeb294c21), (nop, nop), "open-held-kept")
  , same "nesting-kept" "close" 0xe2500001 0xe2500000 "close-Nested-later"
  , same "reschedule-lost" "close" 0x13a00001 0x13a00002 "close-Dispatch-later"
  , ("reschedule-kept", "close", (0x15880134, 0x15840134), (nop, nop), "close-Dispatch-later")
  , ("lock-kept", "close", (0xebffe6d9, 0xebffe6fe), (nop, nop), "close-OuterReturn-later")
  , ("slot-unchecked", "switch", (0xe0532002, 0xe0551001), (0xe3b02000, 0xe3b01000), "switch-other-body-irq")
  , same "irq-stays-masked" "switch" 0xf1080080 nop "switch-0x00000013"
  ]
  where
    same name body old new = (name, body, (old, old), (new, new),)
    nop = 0xe320f000

-- | The journal's hook is in loader A alone.
hookMutants :: [(String, String, (Word32, Word32), (Word32, Word32), String)]
hookMutants =
  [ only "permit-wait-endless" 0xe3a01064 0xe3e01000 "after-write-2"
  , only "unreached-as-asked" 0xe3a08004 0xe3a08002 "after-write-2-no-permit"
  , only "permit-kept" 0xeb1b7c5f 0xe320f000 "after-write-2-no-slot"
  , only "slot-kept" 0xeb19aad5 0xe320f000 "after-write-2-send-refused" ]
  where only name old new = (name, "after_write", (old, old), (new, new),)

-- | The ordered writes stock and the owned bodies share: the kernel words, the global lock and the hook's cell.
sharedWrites :: Domain -> NativeObservation -> Maybe [(Word32, Word32)]
sharedWrites d observation = do
  order <- nativeKernel observation >>= observedOrder
  pure [ (at, fromIntegral value) | OrderedWrite (Write (GuestAddress wide) _) (WriteValue value) <- order, let at = fromIntegral wide
       , at >= table d && at < table d + 0xf00 || at == globalLock || at == hookCell ]

region :: String -> NativeObservation -> B.ByteString
region name observation = fromMaybe B.empty (lookup (RegionId name) (nativeMemory observation))

wordsTo :: (Word32 -> Bool) -> NativeObservation -> [(Word32, Word32)]
wordsTo wanted observation = [(fromIntegral at, fromIntegral value) | OrderedWrite (Write (GuestAddress at) _) (WriteValue value) <- fromMaybe [] (nativeKernel observation >>= observedOrder), wanted (fromIntegral at)]

checks :: Images -> Domain -> Row -> CaseSpec -> Maybe (CaseSpec, NativeObservation) -> NativeObservation -> [String]
checks images d row owned stock subject =
  ["ends " ++ show (caseOutcome owned subject) | not outcome]
    ++ (if ends row then ["register " ++ show register | register <- [R4 .. R11], registerValue subject register /= seed register]
          ++ ["sp" | registerValue subject Sp /= stackTop - 0x10]
          ++ ["cpsr" | registerValue subject Cpsr .&. 0x1ff /= fromMaybe 0 (lookup Cpsr (caseInitial owned)) .&. 0x1ff] else [])
    ++ (case row of { AfterWrite {} -> []; _ -> maybe [] shared stock })
    ++ ["stage " ++ hexWord32 stage ++ ", not " ++ hexWord32 wantedStage | stage /= wantedStage]
    ++ ["lamp " ++ show (map (hexWord32 . snd) lamps) | not blinks, map snd lamps /= wantedLamp]
    ++ ["the wait drove no lamp" | blinks, length lamps < 8]
    ++ own
  where
    outcome = case caseOutcome owned subject of
      OutcomeReturned -> ends row
      OutcomeNoReturnWithin _ _ -> not (ends row)
      _ -> False
    shared (stockSpec, reference) =
      ["stock ends " ++ show (caseOutcome stockSpec reference) | not (stockEnded (caseOutcome stockSpec reference))]
        ++ if not (ends row) then [] else
          ["ordered writes " ++ show (sharedWrites d subject) ++ ", stock's " ++ show (sharedWrites d reference) | sharedWrites d reference /= sharedWrites d subject]
          ++ ["kernel words" | region "kernel" reference /= region "kernel" subject]
          ++ ["lock word" | region "global-lock" reference /= region "global-lock" subject]
          ++ ["controller accesses" | accesses stockSpec reference /= accesses owned subject]
          ++ ["TPIDRURW" | fmap observedTpidrurw (nativeKernel reference) /= fmap observedTpidrurw (nativeKernel subject)]
          ++ case row of
            Open {} -> ["handler" | registerValue reference R0 /= registerValue subject R0]
            Close {} -> ["class " ++ show (registerValue subject R0) | registerValue subject R0 /= leavingWord]
              ++ ["stock's stack" | registerValue reference Sp /= if closeLeaving row == Nested then stackTop - 0x10 else frameAt]
            _ -> []
    -- The bounded wait's frame has barriers of its own.
    accesses ran observation = filter (not . (blinks &&) . barrier) <$> platformOrder ran observation
    barrier event = case event of
      PlatformBarrier _ -> True
      _ -> False
    stockEnded ending = case ending of
      OutcomeStopped _ -> True
      OutcomeReturned -> True
      _ -> False
    leavingWord = case row of
      Close {closeLeaving = Nested} -> 0
      Close {closeLeaving = Dispatch} -> 1
      _ -> 2
    stage = readWordAt (region "witness" subject) (fromIntegral (stageWord d - witness))
    lamps = wordsTo (== lampPort) subject
    lit = 0x40000
    dark = 0x40004
    deep depth = min 15 depth `shiftL` 4
    blinks = d == A && case row of
      Open {openRelease = Held} -> not (ends row)
      Open {openRelease = FreedAt wrap} -> wrap >= 200
      _ -> False
    (wantedStage, wantedLamp) = case row of
      Open {} -> ((if ends row then 2 else 1) .|. deep (openDepth row) .|. openLast row .&. first', [dark | d == A, openLast row == first', openOwner row == 0])
      Close {} ->
        let isFirst = closeLast row .&. first' /= 0
            over = isFirst && closeDepth row == 1
         in (4 .|. deep (closeDepth row) .|. (if isFirst && not over then first' else 0), [if closeLevel row /= 0 then lit else dark | d == A, over])
      FiqHook _ -> (0, [])
      Switch refusal _ | refusal == Taken -> (first', [lit | d == A])
                       | otherwise -> (0, [])
      AfterWrite {} -> if switches then (first', [lit]) else (0, [])
    -- The one call that has core 0 switch: after generation 3, with core 1's first owned interrupt ended.
    switches = case row of
      AfterWrite 3 2 word refused _ -> word /= 0 && word .&. first' == 0 && not refused
      _ -> False
    longest = readWordAt (region "witness" subject) (if d == A then 0x80 else 0x144)
    own = case row of
      Open {} -> ["longest wait " ++ hexWord32 longest | longest /= wantedLongest]
      Switch refusal _ ->
        ["result" | registerValue subject R0 /= if refusal == Taken then 0 else 1]
          ++ ["slot stores " ++ show stores | stores /= if refusal == Taken then [(slotBase d + offset, fst (symbolOf images d name)) | (offset, _, name) <- slots] else []]
      AfterWrite generation step _ _ workers ->
        let asks = (generation, step) == (2, 1)
            sent = asks && workers `elem` [Free, FirstTaken]
            found = readWordAt (region "witness" subject) 0xd4
            timeout = readWordAt (region "permit-cell" subject) 8
            permits = [readWordAt (region "permit-cell" subject) 0, readWordAt (region "permit-cell" subject) 4]
         in ["the step " ++ hexWord32 found | found /= if sent then 2 else if asks then 4 else if switches then 3 else step]
              ++ ["slot stores " ++ show stores | stores /= if switches then [(slotBase d + offset, fst (symbolOf images d name)) | (offset, _, name) <- slots] else []]
              ++ ["the permits " ++ show permits | permits /= [if asks then 166 else 0, if asks && workers `elem` [NoSlot, SendRefused] then 166 else 0]]
              ++ ["the permit's timeout " ++ hexWord32 timeout | asks, timeout == 0 || timeout > 1000]
              ++ ["the workers" | not sent, region "workers" subject /= le (workerSlots workers)]
              ++ ["a message was sent" | not asks || workers `elem` [NoPermit, NoSlot], region "send-cell" subject /= B.replicate 0x28 0]
              ++ concat [ ["the workers, against cpu_submit_async" | region "workers" reference /= region "workers" subject]
                            ++ ["the message, against cpu_submit_async" | region "send-cell" reference /= region "send-cell" subject]
                        | sent, Just (_, reference) <- [stock] ]
              ++ ["no reference" | sent, Nothing <- [stock]]
      _ -> []
    stores = wordsTo (\at -> at - slotBase d < 0x80) subject
    wantedLongest = case row of
      Open {openRelease = FreedAt wrap, openHeld = held} -> fromIntegral (if wrap >= 200 && d == A then 255 else min 255 wrap) `shiftL` 24 .|. held
      _ -> 0

-- | Stock's IRQ entry against `vectors.S`'s: the words before the nesting word's address (the status word's push has two encodings), and the return after the
-- status word's A bit. FIQ's entry takes the lamp code's stack, then stock's words up to the hook's call but the load of its address.
entryWords :: Images -> Domain -> [String]
entryWords images d =
  ["the frame differs from stock's" | take 11 (map at [0x204, 0x208 ..]) /= take 11 owned || at 0x230 /= 0xe92d0002 || owned !! 11 /= 0xe52d1004]
    ++ ["the return differs from stock's" | [w | (n, w) <- zip [0 :: Int ..] (map at [0x34c, 0x350 .. 0x364]), n /= 3, n /= 5] /= [w | (n, w) <- zip [0 :: Int ..] tailWords, n /= 3, n /= 5]]
    ++ ["the FIQ entry differs" | fiq /= (if d == A then [0xe309de00, 0xe340d0b2] else [0xe30ad000, 0xe340d0b2]) ++ map at [0x184, 0x188, 0x18c, 0x190, 0x198, 0x19c]]
    ++ ["A is not cleared" | tailWords !! 3 /= 0xe3c11d05 || tailWords !! 5 /= 0xe16ff001]
  where
    at offset = readWordAt (loaders images M.! show d) offset
    (entries, _, symbols) = linked images M.! show d
    fiqAt = fromIntegral (fst (symbols M.! "xm1_vector_fiq") - fst (symbols M.! "xm1_vector_irq"))
    fiq = [readWordAt entries (fiqAt + 4 * n) | n <- [0 .. 7]]
    count = fromIntegral (snd (symbols M.! "xm1_vector_irq")) `div` 4 :: Int
    owned = [readWordAt entries (4 * n) | n <- [0 .. count - 1]]
    -- A counts the returns into an IT block between the status word and the last load.
    counting = if d == A then 6 else 0
    tailWords = take 6 (drop (count - counting - 7) owned) ++ [last owned]

main :: IO ()
main = do
  args <- getArgs
  (runner, la, lb, fourth, va, vb, bankPath, core1Path, bankSymbols, work, result) <- case args of
    [r, a, b, i, x, y, w, c, z, k, o] -> pure (r, a, b, i, x, y, w, c, z, k, o)
    _ -> die "usage: vector-oracle RUNNER LOADER_A LOADER_B IMAGE_4 VECTORS_A VECTORS_B WAIT_BANK CORE1_BANK WAIT_SYMBOLS WORK RESULT"
  let table' :: FilePath -> IO (M.Map String (Word32, Word32))
      table' path = M.fromList . concatMap entryOf . C.lines <$> B.readFile path
      entryOf line = case map C.unpack (C.words line) of
        [at, size, _, name] | [(a, "")] <- readHex at, [(z, "")] <- readHex size -> [(name, (a, z))]
        _ -> []
      link path = (,,) <$> B.readFile (path ++ "-entries.bin") <*> B.readFile (path ++ "-bodies.bin") <*> table' (path ++ ".symbols")
  pinned <- mapM B.readFile [la, lb]
  links <- mapM link [va, vb]
  bank <- B.readFile bankPath
  secondary <- B.readFile core1Path
  application <- B.readFile fourth
  bankTable <- table' bankSymbols
  unless (map (fmap fst . (`M.lookup` bankTable)) ["xm1_spin_vector_wait", "xm1_core1_vector_wait"] == [Just 0xb285b8, Just 0xb2bbd8]) (die "a wait is not at the address the vectors call")
  let images = Images (M.fromList (zip ["A", "B"] pinned)) (M.fromList (zip ["A", "B"] links)) bank secondary application
      cases = [(d, name, row) | d <- [A, B], (name, row) <- rows d]
      tag d name = map toLower name ++ "-" ++ (if d == A then "a" else "b")
      hasStock row = case row of { Switch {} -> False; AfterWrite {afterGeneration = 2, afterStep = 1, afterWorkers = workers} -> workers `elem` [Free, FirstTaken]; AfterWrite {} -> False; _ -> True }
      stockSpecs = [((show d, name), spec images d Stock Nothing (tag d name ++ "-stock") row) | (d, name, row) <- cases, hasStock row]
      ownedSpecs = [((show d, name), spec images d Owned Nothing (tag d name) row) | (d, name, row) <- cases]
      mutantSpecs =
        [ ((mutant, name), d, row, spec images d Owned (Just (body, pick old, pick new)) (tag d mutant ++ "-mutant") row)
        | (loaderCases, group) <- [([A, B], mutants), ([A], hookMutants)], (mutant, body, old, new, wantedRow) <- group, d <- loaderCases
        , let pick (a, b) = if d == A then a else b
              name = if wantedRow == "open-held-kept" then "open-held-" ++ hexWord32 (otherTag d) ++ "-freed-3" else wantedRow
        , Just row <- [lookup name (rows d)] ]
  createDirectoryIfMissing True work
  stockRuns <- writeBatch (work </> "stock") (map snd stockSpecs) >>= loadObservedBatch runner
  ownedRuns' <- writeBatch (work </> "owned") (map snd ownedSpecs) >>= loadObservedBatch runner
  mutantRuns <- writeBatch (work </> "mutants") [s | (_, _, _, s) <- mutantSpecs] >>= loadObservedBatch runner
  let references = M.fromList (zip (map fst stockSpecs) (zip (map snd stockSpecs) (map snd stockRuns)))
      verdicts = [(show d ++ " " ++ name, checks images d row ownedSpec (M.lookup (show d, name) references) subject) | ((d, name, row), (_, ownedSpec), (_, subject)) <- zip3 cases ownedSpecs ownedRuns']
      static = [(show d ++ " entry words", entryWords images d) | d <- [A, B]]
      caught = [(show d ++ " " ++ mutant, checks images d row mutated (M.lookup (show d, name) references) subject) | (((mutant, name), d, row, mutated), (_, subject)) <- zip mutantSpecs mutantRuns]
      bad = [name | (name, _ : _) <- verdicts ++ static] ++ ["mutant " ++ name | (name, []) <- caught]
  mapM_ (\(name, failures) -> putStrLn (name ++ ": " ++ take 400 (show failures))) [v | v@(_, _ : _) <- verdicts ++ static]
  mapM_ (\name -> putStrLn name) [n ++ ": not detected" | n <- bad, take 6 n == "mutant"]
  putStrLn (show (length verdicts) ++ " rows, " ++ show (length caught) ++ " mutants, " ++ show (length bad) ++ " failures")
  L.writeFile result (L.fromStrict (encodeCanonical (object
    ["holds" .= null bad, "rows" .= [object ["row" .= name, "failures" .= failures] | (name, failures) <- verdicts ++ static], "mutants" .= [object ["mutant" .= name, "differences" .= failures] | (name, failures) <- caught]])))
  unless (null bad && length caught == 2 * length mutants + length hookMutants) exitFailure
