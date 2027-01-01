module Main (main) where

import Control.Monad (forM_, unless)
import qualified Data.ByteString as B
import qualified Data.Map.Strict as M
import Data.Word (Word32)
import qualified Emulation.NativeObservation as N
import Emulation.OwnedCase
import qualified FujiAF.Host as H
import qualified FujiAF.UpdateContainer as U
import qualified Replacement.FixedImage.Layout as Layout
import qualified Replacement.RootTask.Rtb3Receipt as R
import System.Environment (getArgs)

platform, initA, initB, modeEntry, queryEntry, resourceEntry, registerEntry, cleanupEntry, stackTop :: Word32
platform = 0x649624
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

data TimerCut = ConstantTimer | CountResetAfterFirstReservation

data Case = Case
  { caseName :: String, overrides :: [(Word32, [Word32])], traceEnabled :: Word32
  , initialCount :: Word32, published :: Int, completed :: Int, expectedStop :: R.Stop
  , markers :: [(Int, R.Outcome)], expectedStatus :: N.RunnerStatus, timerCut :: TimerCut
  }

written :: Word32 -> R.Outcome
written slot = R.MarkerWritten 12345 slot 0

normal :: Case
normal = Case "later-written" [] 1 0 120 120 R.CleanupReturned
  [(3, written (traceBase + 0x24)), (119, written (traceBase + 0x30))] N.Returned ConstantTimer

cases :: [Case]
cases =
  [ normal
  , normal { caseName = "cleanup-intent-only", overrides = [(cleanupEntry, [spin])]
           , completed = 119, expectedStop = R.CleanupIntent, expectedStatus = N.InstructionBudget }
  , normal { caseName = "resource-ignored-nonzero", overrides = [(resourceEntry, [0xe3e00004, handback])] }
  , Case "init-a-refused" [(initA, [0xe3e00006, handback])] 1 0 108 108 R.InitARefused
      [(3, written (traceBase + 0x24))] N.InstructionBudget ConstantTimer
  , Case "init-b-refused" [(initB, [0xe3e00006, handback])] 1 0 109 109 R.InitBRefused
      [(3, written (traceBase + 0x24))] N.InstructionBudget ConstantTimer
  , Case "alternate" [(modeEntry, [0xe3a00000, handback])] 1 0 120 120 R.AlternateHalt
      [(3, written (traceBase + 0x24))] N.InstructionBudget ConstantTimer
  , Case "alternate-config-writes" [(modeEntry, [0xe3a00000, handback]), (queryEntry, [0xe3a00001, handback])]
      1 0 124 124 R.AlternateHalt [(3, written (traceBase + 0x24))] N.InstructionBudget ConstantTimer
  , Case "platform-intent-only" [(platform, [spin])] 1 0 1 0 R.Running [] N.InstructionBudget ConstantTimer
  , normal { caseName = "marker-disabled", traceEnabled = 0
           , markers = [(3, R.MarkerDisabled 0), (119, R.MarkerDisabled 0)] }
  , normal { caseName = "marker-full", initialCount = 0x1540
           , markers = [(3, R.MarkerFull 0x1540), (119, R.MarkerFull 0x1540)] }
  , normal { caseName = "marker-last-slot", initialCount = 0x153f
           , markers = [(3, written (traceBase + 0x24 + 12 * 0x153f)), (119, R.MarkerFull 0x1540)] }
  , normal { caseName = "count-reset-after-reservation", timerCut = CountResetAfterFirstReservation
           , markers = [(3, R.MarkerWritten 0 (traceBase + 0x24) 0)
                       , (119, R.MarkerWritten 1 (traceBase + 0x24) 0)] }
  ]

addr :: Word32 -> N.GuestAddress
addr = N.GuestAddress . fromIntegral

ram :: String -> Word32 -> Permission -> B.ByteString -> CaseRegion
ram name pc permission bytes = mkRegion (N.RegionId name) (addr pc) (B.length bytes) permission bytes

receiptId :: N.RegionId
receiptId = N.RegionId "receipt"

traceId :: N.RegionId
traceId = N.RegionId "trace-count"
traceSlotId :: N.RegionId
traceSlotId = N.RegionId "trace-slots"

expectedSlots :: Case -> B.ByteString
expectedSlots selected = foldl' writeSlot (B.replicate (0x10000 - 0x24) 0) (markers selected)
  where
    writeSlot slots (index, R.MarkerWritten raw slot tick) =
      let offset = fromIntegral (slot - traceBase - 0x24)
          operation = if index == 3 then 0x01010000 else 0x11010000
          triple = B.concat (map U.putWord32 [operation, 30000 - raw, tick])
      in B.take offset slots <> triple <> B.drop (offset + 12) slots
    writeSlot slots _ = slots

expectedCount :: Case -> Word32
expectedCount selected = case timerCut selected of
  ConstantTimer -> initialCount selected
    + fromIntegral (length [() | (_, R.MarkerWritten _ _ _) <- markers selected])
  CountResetAfterFirstReservation -> 1

stubWords :: Word32 -> [Word32]
stubWords pc
  | pc == modeEntry = [0xe3a00002, handback]
  | pc == queryEntry = [0xe3a00000, handback]
  | pc == initA || pc == initB = [0xe3a00000, handback]
  | pc == registerEntry = [0xe307c531, 0xe583c000, 0xe3a00000, handback]
  | pc == cleanupEntry = [0xe3e00001, handback]
  | pc == 0x72872c = [0xe7f000f0]
  | otherwise = [handback]

stubInstructions :: Case -> Word32 -> [Word32]
stubInstructions selected pc =
  let body = maybe (stubWords pc) id (lookup pc (overrides selected))
      literalOffset = fromIntegral (4 * (length body + 1))
  in [0xe59fc000 + literalOffset, 0xe15d000c, 0x1afffffe] ++ body ++ [stackTop - 16]

stubAddresses :: [Word32]
stubAddresses = [platform, 0x7284ec, 0x72872c, 0x725b54, resourceEntry, 0x69ca24
  , 0x676054, 0x662e48, 0x665224, 0x649070, 0x6490dc, initA, initB
  , 0x69f204, 0x656788, 0x7262cc, 0x724cbc, 0x6a5634, 0x6a59b8
  , queryEntry, 0x6a564c, 0x6a5c08, 0x6568ec, modeEntry, 0x69ca44
  , registerEntry, cleanupEntry]

spec :: B.ByteString -> Case -> CaseSpec
spec boot selected = CaseSpec
  { caseId = caseName selected
  , caseProvenance = "Staged RTB3 task-local ARM link with synthetic retained endpoints"
  , caseExclusion = "No stock service, kernel, IRQ or physical device executes"
  , caseEntry = addr entry
  , caseExit = addr sentinel
  , caseRegions = [ram "bank-header" 0x00aca400 ReadOnly (slice 0x00aca400 32)
      , ram "root-code" entry ReadExecute (slice entry (fromIntegral (0x00ad0000 - entry)))
      , ram "receipt" 0x40ad0000 ReadWrite R.initialReceipt
      , ram "trace-enable" 0x4089ebec ReadOnly (U.putWord32 (traceEnabled selected))
      , ram "trace-pointer" 0x40a5c8b0 ReadOnly (U.putWord32 traceBase)
      , ram "trace-prefix" traceBase ReadWrite (B.replicate 0x20 0)
      , ram "trace-count" (traceBase + 0x20) ReadWrite (U.putWord32 (initialCount selected))
      , ram "trace-slots" (traceBase + 0x24) ReadWrite (B.replicate (0x10000 - 0x24) 0)
      , timerRegion
      , ram "core0-tick" 0x400c0800 ReadOnly (U.putWord32 0)
      , ram "stack" (stackTop - 1024) ReadWrite (B.replicate 1024 0xa5)
      , ram "registration-token" 0x96ca4c ReadWrite (U.putWord32 0x12561000)
      ] ++ [ram ("stub-" ++ show pc) pc ReadExecute (B.concat (map U.putWord32 (stubInstructions selected pc)))
             | pc <- stubAddresses]
        ++ [ram "sentinel" sentinel ReadExecute (U.putWord32 handback)]
  , caseFunctions = (addr entry, fromIntegral (0x00ad0000 - entry))
      : [(addr pc, fromIntegral (4 * length (stubInstructions selected pc))) | pc <- stubAddresses]
  , caseInitial = [(N.Sp, stackTop), (N.Lr, sentinel), (N.Cpsr, 0x13), (N.R12, 0)]
      ++ [(reg, 0) | reg <- [N.R0 .. N.R3]] ++ preserved
  , caseExpectedStatus = expectedStatus selected
  , caseExpectedRegisters = if expectedStatus selected == N.Returned
      then (N.Sp, stackTop) : preserved else []
  , caseExpectedMemory = if expectedStatus selected == N.InstructionBudget
      then [(traceId, U.putWord32 (expectedCount selected))] else []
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

match :: Word32 -> B.ByteString -> Case -> N.NativeObservation -> Either String ()
match stagedBuild nonce selected observed = do
  bytes <- maybe (Left "missing receipt") Right (lookup receiptId (N.nativeMemory observed))
  trace <- maybe (Left "missing stock trace") Right (lookup traceId (N.nativeMemory observed))
  slots <- maybe (Left "missing stock trace slots") Right (lookup traceSlotId (N.nativeMemory observed))
  let header = B.take 128 bytes
      rows = B.drop 128 bytes
  receipt <- either (Left . show) Right (R.decode stagedBuild nonce header rows rows header)
  unless (R.intents receipt == published selected && R.results receipt == completed selected
    && R.stop receipt == expectedStop selected) (Left ("wrong operation prefix: " ++ show (receipt, caseName selected)))
  forM_ (markers selected) $ \(index, expected) -> case drop (index - 1) (R.rows receipt) of
    row : _ | R.outcome row == expected -> Right ()
    other -> Left ("marker " ++ show index ++ " differs: " ++ show other)
  unless (U.word32At trace 0 == expectedCount selected) (Left "stock diagnostic count differs")
  unless (slots == expectedSlots selected) (Left "stock trace slot payload or adjacent sentinel differs")
  forM_ (case caseName selected of
    "platform-intent-only" -> Just (platform + 12)
    "cleanup-intent-only" -> Just (cleanupEntry + 12)
    _ -> Nothing) $ \pc ->
      unless (M.lookup N.Pc (N.nativeRegisters observed) == Just pc)
        (Left "intended retained stub did not spin")
  unless (expectedStop selected `notElem` [R.CleanupIntent, R.CleanupReturned]
    || case drop 117 (R.rows receipt) of
        row : _ -> R.outcome row == R.Registration 0 30001
        _ -> False) (Left "registration lost its raw return or output token")
  if caseName selected == "resource-ignored-nonzero"
    then unless (all (\row -> R.outcome row == R.RawR0 0xfffffffb)
           (take 97 (drop 4 (R.rows receipt)))) (Left "resource returns lost their raw status")
    else Right ()

main :: IO ()
main = getArgs >>= \args -> case args of
  [runner, stagedBoot, directory] -> do
    boot <- H.readRegular 0x2000000 stagedBoot
    H.ensure (B.length boot > 0x00ad1880 && U.word32At boot 0x00aca400 == Layout.recordMagic
      && U.word32At boot 0x00aca408 == 0x7480) "RTB3 staged bank is absent"
    let stagedBuild = U.word32At boot 0x00aca410
        nonce = B.take 16 (B.drop 0x00acffe0 boot)
    let baseSpec = spec boot normal
        badSpSpec = baseSpec { caseId = "retained-sp-mismatch"
          , caseInitial = (N.Sp, stackTop - 8) : filter ((/= N.Sp) . fst) (caseInitial baseSpec) }
    batch <- writeBatch directory (map (spec boot) cases ++ [badSpSpec])
    observed <- loadObservedBatch runner batch
    unless (map fst observed == map (CaseId . caseName) cases ++ [CaseId "retained-sp-mismatch"])
      (H.failH "RTB3 case order differs")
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
  _ -> H.failH "usage: root-rtb3-cases RUNNER STAGED_FFBOOT SCRATCH_DIR"
