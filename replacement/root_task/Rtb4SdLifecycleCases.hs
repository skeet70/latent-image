module Main (main) where

import Control.Monad (forM_)
import qualified Data.ByteString as B
import Data.Char (toLower)
import Data.Word (Word32)
import qualified Emulation.NativeObservation as N
import Emulation.OwnedCase
import qualified FujiAF.Host as H
import qualified Replacement.RootTask.NandGuards as G

data Hook = AbortRequest | InitializedClear
  deriving (Show)

data LatchStart = Fresh | AlreadySet
  deriving (Show)

addr :: Word32 -> N.GuestAddress
addr = N.GuestAddress . fromIntegral

mkCase :: B.ByteString -> Hook -> LatchStart -> (CaseSpec, [IgnoredMemory])
mkCase image hook initial =
  ( CaseSpec
      { caseId = map toLower (show hook ++ "-" ++ show initial)
      , caseProvenance = "Emitted guarded RTB4 SD lifecycle observer and stock continuations"
      , caseExclusion = "Stops at the stock handoff; no controller operation runs."
      , caseEntry = addr start
      , caseExit = addr callerReturn
      , caseRegions = [region ("code-" ++ show at) at ReadExecute bytes | (at, bytes) <- code]
          ++ [region "return-sentinel" callerReturn ReadExecute (word32le 0xe12fff1e),
              region "latch" (latch + 0x40000000) ReadWrite initialLine, region "stack" stack ReadWrite initialStack]
      , caseFunctions = [(addr at, fromIntegral (B.length bytes)) | (at, bytes) <- code]
      , caseInitial = regs ++ [(N.Cpsr, cpsr), (N.Sp, sp), (N.Lr, callerReturn)]
      , caseExpectedStatus = N.StopAddress
      , caseExpectedRegisters = regs ++ [(N.Pc, stop), (N.Cpsr, cpsr), (N.Sp, sp - savedBytes), (N.Lr, stockReturn)]
      , caseExpectedMemory = [(N.RegionId "latch", finalLine), (N.RegionId "stack", expectedStack)]
      , caseIgnoredMemory = []
      , caseCp14Identity = Nothing
      , caseKernel = Just (KernelCase (InstructionLimit 96) (Just (addr stop)) Nothing Nothing Nothing [] [] Nothing Nothing)
      }
  , ignored
  )
  where
    stack = 0xa18000
    sp = stack + 112
    latch = 0xacffc0
    callerReturn = 0x00729004
    cpsr = 0xa0000013
    regs = [(r, 0x12340000 + fromIntegral (fromEnum r)) | r <- [N.R0 .. N.R12]]
    r11 = 0x12340000 + fromIntegral (fromEnum N.R11)
    initialStack = B.replicate 128 0xa5
    (start, stop, stockReturn, saved, ignored, stockCode) = case hook of
      AbortRequest -> (0x71fb60, 0x6f5484, 0x71fb64, [r11, 0x71fb64], [],
        [(0x71fb60, 0x71fb64), (0x6f5480, 0x6f5488)])
      InitializedClear -> (0x6fae5c, 0x6fae60, callerReturn, [r11],
        [IgnoredMemory (N.RegionId "stack") 104 4 PrivateFrame], [(0x6fae5c, 0x6fae64)])
    savedBytes = fromIntegral (length saved * 4)
    expectedStack = B.take (112 - fromIntegral savedBytes) initialStack <> assemble saved <> B.drop 112 initialStack
    fromImage = G.sliceOf image
    finalLine = word32le 1 <> B.drop 4 (fromImage latch (latch + 32))
    initialLine = case initial of
      Fresh -> fromImage latch (latch + 32)
      AlreadySet -> finalLine
    code = [(lo, fromImage lo hi) | (lo, hi) <- (0xacf800, 0xacf844) : stockCode]
    region name at permission bytes = mkRegion (N.RegionId name) (addr at) (B.length bytes) permission bytes

main :: IO ()
main = H.callerArguments 3 >>= \args -> case args of
  [runner, ffboot, directory] -> do
    image <- H.readRegular 0x2000000 ffboot
    H.ensure (B.length image >= 0xacffe0 && B.all (== 0) (G.sliceOf image 0xacffc0 0xacffe0))
      "SD lifecycle case needs a staged zero latch"
    let cases = [mkCase image hook initial | hook <- [AbortRequest, InitializedClear], initial <- [Fresh, AlreadySet]]
    batch <- writeBatch directory (map fst cases)
    observed <- loadObservedBatch runner batch
    H.ensure (map fst observed == map (CaseId . caseId . fst) cases) "SD lifecycle case order differs"
    forM_ (zip cases observed) $ \((spec, ignored), (_, outcome)) -> do
      let registers = [(r, N.lookupRegister r outcome, expected) | (r, expected) <- caseExpectedRegisters spec,
            N.lookupRegister r outcome /= Just expected]
          matches name expected actual = B.length actual == B.length expected &&
            all (\i -> B.index actual i == B.index expected i || any (ignoredAt name i) ignored) [0 .. B.length expected - 1]
          ignoredAt name i span' = ignoredRegion span' == name && i >= ignoredOffset span' &&
            i - ignoredOffset span' < ignoredExtent span'
          memory = [name | (name, expected) <- caseExpectedMemory spec,
            maybe True (not . matches name expected) (lookup name (N.nativeMemory outcome))]
      H.ensure (N.nativeStatus outcome == N.StopAddress && null registers && null memory)
        (caseId spec ++ ": " ++ show (N.nativeStatus outcome, registers, memory))
      putStrLn (caseId spec ++ ": pass")
  _ -> H.failH "usage: rtb4-sd-lifecycle-cases RUNNER STAGED_FFBOOT OUTDIR"
