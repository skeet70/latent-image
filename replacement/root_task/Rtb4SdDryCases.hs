module Main (main) where

import Control.Monad (forM_)
import qualified Data.ByteString as B
import Data.Word (Word32)
import qualified Emulation.NativeObservation as N
import Emulation.OwnedCase
import qualified FujiAF.Host as H
import qualified Replacement.RootTask.NandGuards as G

newtype Phase = Phase Word32 deriving (Eq)

idle, active, claimed, marked, spent :: Phase
idle = Phase 0
active = Phase 1
claimed = Phase 0x80000000
marked = Phase 0x80000001
spent = Phase 0x80000002

data Seam = ReadEnter | WriteEnter | ReadBypass | ReadExit | WriteExit | Abort | Clear | Attach Word32 | Handoff

data Input = Input Phase Word32 Word32 Word32

data Control = Control String Seam Input Input Int

addr :: Word32 -> N.GuestAddress
addr = N.GuestAddress . fromIntegral

dry, stack, sp, frame, payload, caller :: Word32
dry = 0x40acffa0
stack = 0x00a18000
sp = stack + 160
frame = sp + 8
payload = 0x00a18200
caller = 0x00729004

blank :: Phase -> Input
blank phase = Input phase 0 0 0

mount :: Phase -> Word32 -> Input
mount phase ready = Input phase frame (payload + ready) 0

latch :: Phase -> Input
latch phase = Input phase 0 0 1

controls :: [Control]
controls =
  [ Control "read-starts-before-claim" ReadEnter (blank idle) (blank active) 1
  , Control "read-revokes-held-claim" ReadEnter (blank claimed) (blank spent) 1
  , Control "write-revokes-held-claim" WriteEnter (blank claimed) (blank spent) 1
  , Control "read-bypass-does-not-retire-another-producer" ReadBypass (blank active) (blank active) 0
  , Control "read-exit-keeps-outer-producer" ReadExit (blank (Phase 2)) (blank active) 1
  , Control "last-write-exit-releases" WriteExit (blank active) (blank idle) 1
  , Control "abort-revokes-held-claim" Abort (blank claimed) (latch spent) 1
  , Control "clear-revokes-held-claim" Clear (blank claimed) (latch spent) 1
  , Control "flagged-attach-does-not-arm" (Attach 1) (blank idle) (blank idle) 0
  , Control "unflagged-nonzero-attach-arms" (Attach 2) (blank idle) (mount idle 0) 0
  , Control "healthy-mount-marks-once" Handoff (mount idle 1) (Input marked 0 (payload + 1) 0) 2
  , Control "failed-mount-spends" Handoff (mount idle 0) (Input spent 0 payload 0) 1
  , Control "producer-already-active-spends" Handoff (mount active 1) (Input spent 0 (payload + 1) 0) 1
  , Control "later-mount-cannot-rearm" Handoff (mount spent 1) (Input spent 0 (payload + 1) 0) 1
  , Control "unmatched-frame-cannot-claim" Handoff (Input idle (frame + 4) (payload + 1) 0) (Input idle (frame + 4) (payload + 1) 0) 0
  ]

stateBytes :: Input -> B.ByteString
stateBytes (Input (Phase phase) armed source abortSeen) = assemble [phase, armed, source] <> B.replicate 20 0 <> word32le abortSeen <> B.replicate 28 0

mkCase :: B.ByteString -> [(N.GuestAddress, Word32)] -> Control -> CaseSpec
mkCase image functions (Control label seam initial expected _) = CaseSpec
  { caseId = label
  , caseProvenance = "Emitted emulator-only SD dry admission with the stock entry or continuation"
  , caseExclusion = "No stock SD command or cross-core interleaving executes."
  , caseEntry = addr start
  , caseExit = addr exit
  , caseRegions = [region (N.RegionId ("code-" ++ show at)) at ReadExecute bytes | (at, bytes) <- code]
      ++ [region (N.RegionId "exit") caller ReadExecute (assemble [0xe12fff1e, 0xe12fff1e]),
          region (N.RegionId "state") dry ReadWrite (stateBytes initial), region (N.RegionId "stack") stack ReadWrite (stackFor seam)]
  , caseFunctions = [(addr start, entryBytes), (addr stop, 4)] ++ [(addr lo, hi - lo) | (lo, hi) <- epilogue] ++ functions
  , caseInitial = regs ++ [(N.Cpsr, 0xa0000013), (N.Sp, sp), (N.Lr, exit)]
  , caseExpectedStatus = N.StopAddress
  , caseExpectedRegisters = regs ++ [(N.Pc, stop), (N.Cpsr, flags), (N.Sp, stoppedSp), (N.Lr, link)]
  , caseExpectedMemory = [(N.RegionId "state", stateBytes expected)]
  , caseIgnoredMemory = []
  , caseCp14Identity = Nothing
  , caseKernel = Just (KernelCase (InstructionLimit 384) (Just (addr stop)) Nothing Nothing Nothing [] [] Nothing Nothing)
  }
  where
    exit = case seam of ReadBypass -> caller + 4; _ -> caller
    (start, stop, link) = case seam of
      ReadEnter -> (0x6fa70c, 0x6f4910, 0x6fa710)
      WriteEnter -> (0x6fa248, 0x6f45d4, 0x6fa24c)
      ReadBypass -> (0x6fa6e0, caller, exit)
      ReadExit -> (0x6f4b24, 0x6f4b28, caller)
      WriteExit -> (0x6f4908, 0x6f490c, caller)
      Abort -> (0x71fb60, 0x6f5480, 0x71fb64)
      Clear -> (0x6fae5c, 0x6fae60, caller)
      Attach flag -> (0x712220, if flag == 1 then 0x712228 else 0x71222c, caller)
      Handoff -> (0x71ff08, 0x71ff1c, caller)
    (fp, stoppedSp) = case seam of
      ReadBypass -> (sp + 32, sp + 36)
      ReadExit -> (sp + 60, sp + 28)
      WriteExit -> (sp + 68, sp + 36)
      Clear -> (sp + 40, sp - 4)
      _ -> (frame + 32, sp)
    regs = [(register, value register) | register <- [N.R0 .. N.R12]]
    value N.R3 = case seam of Attach flag -> flag; _ -> 0x12340003
    value N.R5 = payload
    value N.R6 = 0
    value N.R7 = frame
    value N.R11 = fp
    value r = 0x12340000 + fromIntegral (fromEnum r)
    flags = case seam of
      Attach flag -> if flag == 1 then 0x60000013 else 0x20000013
      _ -> 0xa0000013
    entryBytes = case seam of Attach _ -> 8; _ -> 4
    epilogue = case seam of ReadBypass -> [(0x6fa710, 0x6fa718)]; _ -> []
    code = [(lo, G.sliceOf image lo hi) | (lo, hi) <-
      [(0xacf800, 0xacffa0), (start, start + entryBytes)] ++ epilogue ++ [(stop, stop + 4) | stop /= caller]]
    region name at permission bytes = mkRegion name (addr at) (B.length bytes) permission bytes

stackBytes :: B.ByteString
stackBytes = B.replicate 160 0xa5 <> assemble [0x12345678, 0x23456789, 0x2c00] <> B.replicate 84 0xa5

stackFor :: Seam -> B.ByteString
stackFor ReadBypass =
  B.take 160 stackBytes <> assemble [0x12340004, payload, 0, frame, 0x12340008, 0x12340009, 0x1234000a, sp + 32, caller] <>
    B.drop 196 stackBytes
stackFor _ = stackBytes

main :: IO ()
main = H.callerArguments 4 >>= \args -> case args of
  [runner, ffboot, symbolsPath, out] -> do
    image <- H.readRegular 0x2000000 ffboot
    H.ensure (B.length image >= 0xacffe0 && B.all (== 0) (G.sliceOf image 0xacffa0 0xacffe0))
      "SD dry case needs the staged zero state and latch"
    let names = map ("xm1_rtb4_dry_" ++)
          ["read", "write", "read_exit", "write_exit", "abort", "clear", "attach", "mount", "handoff",
           "invalidate", "producer_enter", "producer_exit", "arm", "mount_ok", "mark", "dispatch"]
    symbols <- parseSymbols names symbolsPath
    let functions = [(addr 0xacf800,32), (addr 0xacf820,36)] ++ map (functionSymbol symbols) names
        specs = map (mkCase image functions) controls
    batch <- writeBatch out specs
    outcomes <- loadObservedBatch runner batch
    H.ensure (map fst outcomes == map (CaseId . caseId) specs) "SD dry case order differs"
    forM_ (zip3 controls specs outcomes) $ \(Control _ seam _ _ stores, spec, (_, observation)) -> do
      let bad = [(r, N.lookupRegister r observation, value) | (r, value) <- caseExpectedRegisters spec,
                   N.lookupRegister r observation /= Just value]
          memory = N.nativeMemory observation
          stackOffset = case seam of Clear -> 156; _ -> 160
          expectedStack = case seam of
            Clear -> word32le (sp + 40) <> B.drop 160 stackBytes
            _ -> B.drop 160 (stackFor seam)
          expectedMemory = all (\(name, bytes) -> lookup name memory == Just bytes) (caseExpectedMemory spec)
          phaseWrites = length . filter ((== addr dry) . N.writeAddress) <$> N.provenanceWrites (N.nativeProvenance observation)
      H.ensure (N.nativeStatus observation == N.StopAddress && null bad && expectedMemory && phaseWrites == Just stores &&
        (B.drop stackOffset <$> lookup (N.RegionId "stack") memory) == Just expectedStack)
        (caseId spec ++ ": " ++ show (N.nativeStatus observation, bad, expectedMemory, phaseWrites))
      putStrLn (caseId spec ++ ": pass")
  _ -> H.failH "usage: rtb4-sd-dry-cases RUNNER STAGED_FFBOOT LINKED_SYMBOLS OUTDIR"
