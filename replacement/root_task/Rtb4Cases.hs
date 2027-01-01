module Main (main) where

import Control.Monad (forM_, unless)
import qualified Data.ByteString as B
import Data.Bits ((.&.), (.|.), shiftL, testBit)
import qualified Data.Map.Strict as M
import Data.Word (Word32)
import qualified Emulation.NativeObservation as N
import Emulation.OwnedCase
import qualified FujiAF.Host as H
import qualified FujiAF.UpdateContainer as U
import qualified Replacement.FixedImage.Layout as Layout
import qualified Replacement.RootTask.Rtb4Receipt as R
import System.Environment (getArgs)

platform, markerEntry, initA, initB, modeEntry, queryEntry, resourceEntry, registerEntry, cleanupEntry, stackTop :: Word32
platform = 0x649624
markerEntry = 0x72872c
initA = 0x6a9354
initB = 0x6ac2b4
modeEntry = 0x69cfa4
queryEntry = 0x6a5920
resourceEntry = 0x7247ac
registerEntry = 0x725424
cleanupEntry = 0x72612c
stackTop = 0xa10e00

handback, spin :: Word32
handback = 0xe12fff1e
spin = 0xeafffffe

traceBase :: Word32
traceBase = 0x40802000

data Endpoint = Clobber | Stock
  deriving (Eq)
data MarkerCut = NoCut | InitialCut | LaterCut
data TimerCut = ConstantTimer | CountResetAfterFirstReservation
  deriving (Eq)
data RegistrationResult = Registered | Refused

data Case = Case
  { caseName :: String, endpoint :: Endpoint, overrides :: [(Word32, [Word32])]
  , markerCut :: MarkerCut, traceEnabled :: Word32, initialCount :: Word32, timerCut :: TimerCut
  , published :: Int, completed :: Int, expectedStop :: R.Stop, expectedStatus :: N.RunnerStatus
  , expectedMarkers :: [(Int, R.Outcome)], writtenSlots :: [(Word32, Word32)]
  , registrationResult :: RegistrationResult, stopPc :: Maybe Word32
  }

normal :: Case
normal = Case "clobber-normal" Clobber [] NoCut 0 0 ConstantTimer 120 120 R.CleanupReturned N.Returned
  [(3, R.VoidHandback), (119, R.VoidHandback)] [] Registered Nothing

stock :: Case
stock = normal { caseName = "stock-enabled", endpoint = Stock, traceEnabled = 1
  , writtenSlots = [(0x24, 0x01010000), (0x30, 0x11010000)] }

cases :: [Case]
cases =
  [ normal
  , normal { caseName = "clobber-cleanup-intent", overrides = [(cleanupEntry, [spin])]
           , completed = 119, expectedStop = R.CleanupIntent, expectedStatus = N.InstructionBudget
           , stopPc = Just (cleanupEntry + 12) }
  , normal { caseName = "clobber-resource-nonzero", overrides = [(resourceEntry, [0xe3e00004, handback])] }
  , normal { caseName = "clobber-init-a-refused", overrides = [(initA, [0xe3e00006, handback])]
           , published = 108, completed = 108, expectedStop = R.InitARefused
           , expectedStatus = N.InstructionBudget, expectedMarkers = [(3, R.VoidHandback)]
           , stopPc = Just 0xaca574 }
  , normal { caseName = "clobber-init-b-refused", overrides = [(initB, [0xe3e00006, handback])]
           , published = 109, completed = 109, expectedStop = R.InitBRefused
           , expectedStatus = N.InstructionBudget, expectedMarkers = [(3, R.VoidHandback)]
           , stopPc = Just 0xaca59c }
  , normal { caseName = "clobber-alternate", overrides = [(modeEntry, [0xe3a00000, handback])]
           , expectedStop = R.AlternateHalt, expectedStatus = N.InstructionBudget
           , expectedMarkers = [(3, R.VoidHandback)], stopPc = Just 0xaca7dc }
  , normal { caseName = "clobber-alternate-writes"
           , overrides = [(modeEntry, [0xe3a00000, handback]), (queryEntry, [0xe3a00001, handback])]
           , published = 124, completed = 124, expectedStop = R.AlternateHalt
           , expectedStatus = N.InstructionBudget, expectedMarkers = [(3, R.VoidHandback)]
           , stopPc = Just 0xaca7dc }
  , normal { caseName = "clobber-initial-marker-open", markerCut = InitialCut
           , published = 3, completed = 2, expectedStop = R.Running
           , expectedStatus = N.InstructionBudget, expectedMarkers = [(3, R.IntentOnly)]
           , stopPc = Just (markerEntry + 12) }
  , normal { caseName = "clobber-later-marker-open", markerCut = LaterCut
           , published = 119, completed = 118, expectedStop = R.Running
           , expectedStatus = N.InstructionBudget, expectedMarkers = [(3, R.VoidHandback), (119, R.IntentOnly)]
           , stopPc = Just (markerEntry + 24) }
  , normal { caseName = "clobber-registration-refused"
           , overrides = [(registerEntry, [0xe307c531, 0xe583c000, 0xe3a00006, handback])]
           , registrationResult = Refused }
  , stock
  , stock { caseName = "stock-disabled", traceEnabled = 0, writtenSlots = [] }
  , stock { caseName = "stock-full", initialCount = 0x1540, writtenSlots = [] }
  , stock { caseName = "stock-last-slot", initialCount = 0x153f
          , writtenSlots = [(0x24 + 12 * 0x153f, 0x01010000)] }
  , stock { caseName = "stock-reset-after-reservation", timerCut = CountResetAfterFirstReservation
          , writtenSlots = [(0x24, 0x11010000)] }
  ]

addr :: Word32 -> N.GuestAddress
addr = N.GuestAddress . fromIntegral

ram :: String -> Word32 -> Permission -> B.ByteString -> CaseRegion
ram name pc permission bytes = mkRegion (N.RegionId name) (addr pc) (B.length bytes) permission bytes

receiptId, tickId, traceId, traceSlotId :: N.RegionId
receiptId = N.RegionId "receipt"
tickId = N.RegionId "core0-tick"
traceId = N.RegionId "trace-count"
traceSlotId = N.RegionId "trace-slots"

expectedCount :: Case -> Word32
expectedCount selected
  | traceEnabled selected == 0 = initialCount selected
  | initialCount selected >= 0x1540 = initialCount selected
  | timerCut selected == CountResetAfterFirstReservation = 1
  | otherwise = min 0x1540 (initialCount selected + 2)

expectedSlots :: Case -> B.ByteString
expectedSlots selected = foldl writeSlot (B.replicate (0x10000 - 0x24) 0) (writtenSlots selected)
  where
    writeSlot slots (slot, operation) =
      let offset = fromIntegral (slot - 0x24)
          raw = if timerCut selected == CountResetAfterFirstReservation then 1 else 12345
          triple = B.concat (map U.putWord32 [operation, 30000 - raw, 0])
      in B.take offset slots <> triple <> B.drop (offset + 12) slots

stubWords :: Word32 -> [Word32]
stubWords pc
  | pc == modeEntry = [0xe3a00002, handback]
  | pc == queryEntry = [0xe3a00000, handback]
  | pc == initA || pc == initB = [0xe3a00000, handback]
  | pc == registerEntry = [0xe307c531, 0xe583c000, 0xe3a00000, handback]
  | pc == cleanupEntry = [0xe3e00001, handback]
  | otherwise = [handback]

stubInstructions :: Case -> Word32 -> [Word32]
stubInstructions selected pc =
  let body = if pc == markerEntry then case markerCut selected of
        NoCut -> [0xe3a00009, 0xe3a0100a, 0xe3a0200b, 0xe3a0300c, 0xe3a0c00d, handback]
        InitialCut -> [spin]
        LaterCut -> [0xe59fc00c, 0xe150000c, 0x1a000000, spin, handback, 0x11010000]
        else maybe (stubWords pc) id (lookup pc (overrides selected))
      literalOffset = fromIntegral (4 * (length body + 1))
  in [0xe59fc000 + literalOffset, 0xe15d000c, 0x1afffffe] ++ body ++ [stackTop - 16]

stubAddresses :: [Word32]
stubAddresses = [platform, 0x7284ec, markerEntry, 0x725b54, resourceEntry, 0x69ca24
  , 0x676054, 0x662e48, 0x665224, 0x649070, 0x6490dc, initA, initB
  , 0x69f204, 0x656788, 0x7262cc, 0x724cbc, 0x6a5634, 0x6a59b8
  , queryEntry, 0x6a564c, 0x6a5c08, 0x6568ec, modeEntry, 0x69ca44
  , registerEntry, cleanupEntry]

spec :: B.ByteString -> Case -> CaseSpec
spec boot selected = CaseSpec
  { caseId = caseName selected
  , caseProvenance = "Staged RTB4 task-local ARM link; exact retained marker or synthetic void endpoint"
  , caseExclusion = "No stock kernel, IRQ or physical device executes"
  , caseEntry = addr entry
  , caseExit = addr sentinel
  , caseRegions = [ram "bank-header" 0x00aca400 ReadOnly (slice 0x00aca400 32)
      , ram "root-code" entry ReadExecute (slice entry (fromIntegral (0x00ad0000 - entry)))
      , ram "receipt" 0x40ad0000 ReadWrite R.initialReceipt
      , ram "core0-tick" 0x400c0800 ReadOnly (U.putWord32 0)
      , ram "stack" (stackTop - 1024) ReadWrite (B.replicate 1024 0xa5)
      , ram "registration-token" 0x96ca4c ReadWrite (U.putWord32 0x12561000)
      ] ++ (if endpoint selected == Clobber then [] else
      [ ram "trace-enable" 0x4089ebec ReadOnly (U.putWord32 (traceEnabled selected))
      , ram "trace-pointer" 0x40a5c8b0 ReadOnly (U.putWord32 traceBase)
      , ram "trace-prefix" traceBase ReadWrite (B.replicate 0x20 0)
      , ram "trace-count" (traceBase + 0x20) ReadWrite (U.putWord32 (initialCount selected))
      , ram "trace-slots" (traceBase + 0x24) ReadWrite (B.replicate (0x10000 - 0x24) 0)
      , timerRegion
      ]) ++ [ram ("stub-" ++ show pc) pc ReadExecute (B.concat (map U.putWord32 (stubInstructions selected pc)))
             | pc <- stubAddresses, pc /= markerEntry || endpoint selected == Clobber]
        ++ [ram "stock-marker" markerEntry ReadExecute (slice markerEntry 120) | endpoint selected == Stock]
        ++ [ram "sentinel" sentinel ReadExecute (U.putWord32 handback)]
  , caseFunctions = (addr entry, fromIntegral (0x00ad0000 - entry))
      : [(addr pc, fromIntegral (4 * length (stubInstructions selected pc)))
        | pc <- stubAddresses, pc /= markerEntry || endpoint selected == Clobber]
      ++ [(addr markerEntry, 120) | endpoint selected == Stock]
  , caseInitial = [(N.Sp, stackTop), (N.Lr, sentinel), (N.Cpsr, 0x13), (N.R12, 0)]
      ++ [(reg, 0) | reg <- [N.R0 .. N.R3]] ++ preserved
  , caseExpectedStatus = expectedStatus selected
  , caseExpectedRegisters = if expectedStatus selected == N.Returned
      then (N.Sp, stackTop) : preserved else []
  , caseExpectedMemory = if expectedStatus selected == N.InstructionBudget
      then [(tickId, U.putWord32 0)] else []
  , caseIgnoredMemory = []
  , caseCp14Identity = Nothing
  , caseKernel = Just (KernelCase (InstructionLimit 260000) Nothing Nothing Nothing Nothing [] [] Nothing Nothing)
  }
  where
    entry = 0x00aca420
    sentinel = 0x32000000
    preserved = [(reg, 0x12340000 + fromIntegral (fromEnum reg)) | reg <- [N.R4 .. N.R11]]
    timerRegion = case timerCut selected of
      ConstantTimer -> ram "timer-count" 0xfff91000 ReadOnly (U.putWord32 12345)
      CountResetAfterFirstReservation ->
        withCountingTimer 1 12346 [TimerStore 1 (addr (traceBase + 0x20)) 0]
          (ram "timer-count" 0xfff91000 ReadOnly (U.putWord32 12345))
    slice :: Word32 -> Int -> B.ByteString
    slice address size = B.take size (B.drop (fromIntegral address) boot)

markerCalls :: B.ByteString -> [Word32]
markerCalls boot =
  [pc | pc <- [0x00aca420, 0x00aca424 .. 0x00acffdc],
        let instruction = U.word32At boot (fromIntegral pc),
        (instruction .&. 0xff000000) == 0xeb000000,
        let offset = (instruction .&. 0x00ffffff) `shiftL` 2,
        let displacement = if testBit instruction 23 then offset .|. 0xfc000000 else offset,
        pc + 8 + displacement == markerEntry]

match :: Word32 -> B.ByteString -> Case -> N.NativeObservation -> Either String ()
match stagedBuild nonce selected observed = do
  bytes <- maybe (Left "missing receipt") Right (lookup receiptId (N.nativeMemory observed))
  let header = B.take 128 bytes
      rows = B.drop 128 bytes
  receipt <- either (Left . show) Right (R.decode stagedBuild nonce header rows rows header)
  unless (R.intents receipt == published selected && R.results receipt == completed selected
    && R.stop receipt == expectedStop selected) (Left ("wrong operation prefix: " ++ show (receipt, caseName selected)))
  forM_ (expectedMarkers selected) $ \(index, expected) -> case drop (index - 1) (R.rows receipt) of
    row : _ | R.outcome row == expected -> Right ()
    other -> Left ("retained marker " ++ show index ++ " differs: " ++ show other)
  if endpoint selected == Clobber then pure () else do
    trace <- maybe (Left "missing stock trace count") Right (lookup traceId (N.nativeMemory observed))
    slots <- maybe (Left "missing stock trace slots") Right (lookup traceSlotId (N.nativeMemory observed))
    unless (U.word32At trace 0 == expectedCount selected) (Left "stock trace count differs independently of RTB4 receipt")
    unless (slots == expectedSlots selected) (Left "stock slots or adjacent sentinel differ independently of RTB4 receipt")
  forM_ (stopPc selected) $ \pc ->
    unless (M.lookup N.Pc (N.nativeRegisters observed) == Just pc)
      (Left "instruction-budget stop differs from the expected endpoint")
  let registrationStatus = case registrationResult selected of
        Registered -> 0
        Refused -> 6
  unless (expectedStop selected `notElem` [R.CleanupIntent, R.CleanupReturned]
    || case drop 117 (R.rows receipt) of
        row : _ -> R.outcome row == R.Registration registrationStatus 30001
        _ -> False) (Left "registration lost its raw return or output token")
  if caseName selected == "clobber-resource-nonzero"
    then unless (all (\row -> R.outcome row == R.RawR0 0xfffffffb)
           (take 97 (drop 4 (R.rows receipt)))) (Left "resource returns lost their raw status")
    else pure ()

main :: IO ()
main = getArgs >>= \args -> case args of
  [runner, stagedBoot, directory] -> do
    boot <- H.readRegular 0x2000000 stagedBoot
    H.ensure (B.length boot > 0x00ad1880 && U.word32At boot 0x00aca400 == Layout.recordMagic
      && U.word32At boot 0x00aca408 == 0x7480) "RTB4 staged bank is absent"
    let stagedBuild = U.word32At boot 0x00aca410
        nonce = B.take 16 (B.drop 0x00acffe0 boot)
        calls = markerCalls boot
        baseSpec = spec boot normal
        badSpSpec = baseSpec { caseId = "retained-sp-mismatch"
          , caseInitial = (N.Sp, stackTop - 8) : filter ((/= N.Sp) . fst) (caseInitial baseSpec) }
    H.ensure (case calls of [firstPc, secondPc] -> firstPc < secondPc; _ -> False)
      "RTB4 does not contain two distinct direct stock marker BLs"
    batch <- writeBatch directory (map (spec boot) cases ++ [badSpSpec])
    observed <- loadObservedBatch runner batch
    unless (map fst observed == map (CaseId . caseName) cases ++ [CaseId "retained-sp-mismatch"])
      (H.failH "RTB4 case order differs")
    forM_ (zip cases (take (length cases) observed)) $ \(selected, (_, outcome)) -> do
      let result = match stagedBuild nonce selected outcome
      H.ensure (N.nativeStatus outcome == expectedStatus selected && result == Right ())
        (caseName selected ++ ": " ++ show (N.nativeStatus outcome, result))
      putStrLn (caseName selected ++ ": pass")
    case drop (length cases) observed of
      [(CaseId "retained-sp-mismatch", outcome)] ->
        H.ensure (N.nativeStatus outcome == N.InstructionBudget
          && M.lookup N.Pc (N.nativeRegisters outcome) == Just (platform + 8))
          "wrong retained-SP case did not stop at its own guard"
      _ -> H.failH "retained-SP case missing"
    putStrLn "retained-sp-mismatch: pass"
  _ -> H.failH "usage: root-rtb4-cases RUNNER STAGED_FFBOOT SCRATCH_DIR"
