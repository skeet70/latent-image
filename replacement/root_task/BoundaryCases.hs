module Main (main) where

import Control.Monad (forM_, unless)
import qualified Data.ByteString as B
import Data.Word (Word32)
import qualified Emulation.NativeObservation as N
import Emulation.OwnedCase
import qualified FujiAF.FirstStage as F
import qualified FujiAF.Host as H
import qualified FujiAF.UpdateContainer as U
import Replacement.RootTask.BoundaryReceipt
import System.Environment (getArgs)

data Stop = Return | Stall (Maybe Word32)
data Case = Case String Stop [(Word32, [Word32])] Receipt [(N.Register, Word32)]

platform, initB, modeEntry, laterEntry, registerEntry, cleanupEntry, stackTop :: Word32
platform = 0x649624
initB = 0x6ac2b4
modeEntry = 0x69cfa4
laterEntry = 0x69ca44
registerEntry = 0x725424
cleanupEntry = 0x72612c
stackTop = 0xa10e00

handback, spin :: Word32
handback = 0xe12fff1e
spin = 0xeafffffe

registrationArgs :: [(N.Register, Word32)]
registrationArgs = [(N.R0,30), (N.R1,0), (N.R2,0x69cc18), (N.R3,0x96ca4c)]

cases :: [Case]
cases =
  [ stall "before-selected-calls" platform (Receipt Entered Nothing ModeAbsent SubmissionAbsent RegistrationAbsent CleanupAbsent) []
  , Case "init-b-refused" (Stall Nothing) [(initB,[0xe3e00006,handback])]
      (Receipt InitBRefused (Just (-7)) ModeAbsent SubmissionAbsent RegistrationAbsent CleanupAbsent) []
  , stall "mode-in-flight" modeEntry (Receipt ModeInFlight Nothing ModePending SubmissionAbsent RegistrationAbsent CleanupAbsent) []
  , Case "alternate-mode" (Stall Nothing) [(modeEntry,[0xe3a00000,handback])]
      (Receipt ModeReturned Nothing AlternateMode SubmissionAbsent RegistrationAbsent CleanupAbsent) []
  , stall "submission-in-flight" laterEntry (Receipt LaterInFlight Nothing (LaterMode 2) SubmissionPending RegistrationAbsent CleanupAbsent) []
  , stall "registration-in-flight" registerEntry
      (Receipt RegistrationInFlight Nothing (LaterMode 2) SubmissionHandback RegistrationPending CleanupAbsent) registrationArgs
  , stall "cleanup-without-handback" cleanupEntry
      (Receipt CleanupRequested Nothing (LaterMode 2) SubmissionHandback (RegistrationReturn 0 30001) CleanupPending) [(N.R0,0)]
  , Case "cleanup-after-registration-refused" Return
      [(registerEntry, [0xe307c531,0xe583c000,0xe3e00008,handback])]
      (Receipt CleanupReturned Nothing (LaterMode 2) SubmissionHandback (RegistrationReturn (-9) 30001) (CleanupHandback (-2))) [(N.R0,0xfffffffe)]
  ]
  where
    stall label pc observed regs = Case label (Stall (Just pc)) [(pc,[spin])] observed regs

addr :: Word32 -> N.GuestAddress
addr = N.GuestAddress . fromIntegral

ram :: String -> Word32 -> Permission -> B.ByteString -> CaseRegion
ram name pc permission bytes = mkRegion (N.RegionId name) (addr pc) (B.length bytes) permission bytes

receiptId :: N.RegionId
receiptId = N.RegionId "receipt"

spec :: B.ByteString -> Word32 -> Word32 -> Case -> CaseSpec
spec body entry recordAddress (Case name stop overrides _ registers) = CaseSpec
  { caseId = name
  , caseProvenance = "Exact linked Root boundary ARM task, synthetic retained call endpoints"
  , caseExclusion = "No retained service code, IRQ, kernel or device executes"
  , caseEntry = addr entry
  , caseExit = addr sentinel
  , caseRegions = [ram ("code-" ++ show pc) pc ReadExecute image | (pc,image) <- code] ++
       [ram "receipt" (recordAddress + 0x40000000) ReadWrite initial,
        ram "core0-tick" 0x400c0800 ReadOnly (U.putWord32 0),
        ram "stack" (stackTop - 1024) ReadWrite (B.replicate 1024 0xa5),
       ram "registration-token" 0x96ca4c ReadWrite (U.putWord32 0x12561000)]
  , caseFunctions = [(addr pc, fromIntegral (B.length image)) | (pc,image) <- code, pc /= sentinel]
  , caseInitial = [(N.Sp,stackTop),(N.Lr,sentinel),(N.Cpsr,0x13),(N.R12,0)]
      ++ [(reg, 0) | reg <- [N.R0 .. N.R3]] ++ preserved
  , caseExpectedStatus = case stop of Return -> N.Returned; Stall _ -> N.InstructionBudget
  , caseExpectedRegisters = registers ++ case stop of
      Return -> (N.Sp,stackTop) : preserved
      Stall pc -> (N.Sp,stackTop - 16) : [(N.Pc, at) | Just at <- [pc]]
  , caseExpectedMemory = []
  , caseIgnoredMemory = []
  , caseCp14Identity = Nothing
  , caseKernel = Just (KernelCase (InstructionLimit 1600) Nothing Nothing Nothing Nothing [] [] Nothing Nothing)
  }
  where
    sentinel = 0x32000000
    preserved = [(reg, 0x12340000 + fromIntegral (fromEnum reg)) | reg <- [N.R4 .. N.R11]]
    (text, initial) = B.splitAt (fromIntegral (recordAddress - entry)) body
    code = (entry,text) : [(pc, B.concat (map U.putWord32 (maybe stock id (lookup pc overrides)))) | (pc,stock) <- stubs]
    stubs =
      [ (modeEntry,[0xe3a00002,handback]), (laterEntry,[0xe3a000ab,handback]),
        (registerEntry,[0xe307c531,0xe583c000,0xe3a00000,handback]), (cleanupEntry,[0xe3e00001,handback]),
        (0x6a9354,[0xe3a00000,handback]), (initB,[0xe3a00000,handback]), (0x6a5920,[0xe3a00000,handback])
      ] ++ [(pc,[handback]) | pc <-
        [platform,0x7284ec,0x72872c,0x725b54,0x7247ac,0x69ca24,0x676054,0x662e48,0x665224,
         0x649070,0x6490dc,0x69f204,0x656788,0x7262cc,0x724cbc,0x6a5634,0x6a59b8,0x6a564c,0x6a5c08,0x6568ec]]
        ++ [(sentinel,[handback])]

main :: IO ()
main = getArgs >>= \args -> case args of
  [runner, bodyPath, symbolsPath, directory] -> do
    body <- H.readRegular 0x10000 bodyPath
    names <- H.readRegular 0x10000 symbolsPath >>= either H.failH pure . F.parseSymbols
    let address name = F.symbolAddress <$> either H.failH pure (F.lookupSymbol names name)
    entry <- address "xm1_root_task"
    recordAddress <- address "XM1_ROOT_BOUNDARY"
    H.ensure (recordAddress > entry && B.drop (fromIntegral (recordAddress - entry)) body == initialReceipt)
      "Root binary does not end in the Empty boundary receipt"
    let specs = map (spec body entry recordAddress) cases
    batch <- writeBatch directory specs
    observed <- loadObservedBatch runner batch
    unless (map fst observed == map (CaseId . caseId) specs) (H.failH "Root boundary case order differs")
    forM_ (zip3 cases specs observed) $ \(Case name _ _ expected _, test, (_, outcome)) -> do
      let decoded = do
            bytes <- lookup receiptId (N.nativeMemory outcome)
            pure (decodeBoundary bytes bytes)
          badRegisters = [(reg, N.lookupRegister reg outcome, value) | (reg,value) <- caseExpectedRegisters test,
                          N.lookupRegister reg outcome /= Just value]
          cpsr = N.lookupRegister N.Cpsr outcome
          matchesReceipt actual = observedReceipt actual == expected
            && all (maybe True (== Tick 0))
              (concatMap (\ticks -> [entryTick ticks, returnTick ticks])
                [modeTicks actual, submissionTicks actual, registrationTicks actual, cleanupTicks actual])
      H.ensure (N.nativeStatus outcome == caseExpectedStatus test && null badRegisters
        && maybe False ((== 0x13) . (`mod` 512)) cpsr
        && maybe False (either (const False) matchesReceipt) decoded)
        (name ++ ": " ++ show (N.nativeStatus outcome, badRegisters, cpsr, decoded))
      putStrLn (name ++ ": pass")
  _ -> H.failH "usage: root-boundary-cases RUNNER BODY SYMBOLS SCRATCH_DIR"
