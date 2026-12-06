module Main (main) where

import Control.Monad (unless)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as BC
import Data.Either (isLeft)
import Data.IORef (modifyIORef', newIORef, readIORef)
import qualified Data.Map.Strict as M
import Data.Word (Word32)
import Emulation.NativeObservation
import Emulation.OwnedCase
import qualified Replacement.RtosPlatform.Aggregate as Agg
import Replacement.RtosScheduler.S3bDispatch
import Replacement.RtosScheduler.S3bTally (Role (..))
import System.Environment (getArgs, getEnv)
import System.Exit (exitFailure)
import System.FilePath ((</>))

-- | An owned caller at 0x1000 that branches with BL to TARGET. Both bodies start with a TPIDRURW
-- write, which the native runner does not execute.
callCase :: String -> Word32 -> Word32 -> CaseSpec
callCase label stop target = CaseSpec
  { caseId = label
  , caseProvenance = "S3bDispatchTests.hs: hand-encoded A32 caller and bodies"
  , caseExclusion = "none"
  , caseEntry = GuestAddress 0x1000
  , caseExit = GuestAddress 0x2000
  , caseRegions =
      [ mkRegion (RegionId "caller") (GuestAddress 0x1000) 8 ReadExecute (assemble [0xeb000000 + (target - 0x1008) `div` 4, 0xe12fff1e])
      , mkRegion (RegionId "dispatch") (GuestAddress 0x1100) 8 ReadExecute body
      , mkRegion (RegionId "other") (GuestAddress 0x1200) 8 ReadExecute body
      , mkRegion (RegionId "exit") (GuestAddress 0x2000) 4 ReadExecute (word32le 0xe7f000f0)
      , mkRegion (RegionId "stack") (GuestAddress 0x3000) 0x100 ReadWrite (B.replicate 0x100 0)
      ]
  , caseFunctions = [(GuestAddress at, 8) | at <- [0x1000, 0x1100, 0x1200]]
  , caseInitial = [(r, 0) | r <- [R0 .. R12]] ++ [(Sp, 0x3100), (Lr, 0x2000), (Cpsr, 0xd3)]
  , caseExpectedStatus = StopAddress
  , caseExpectedRegisters = [(R0, 0)]
  , caseExpectedMemory = []
  , caseIgnoredMemory = []
  , caseCp14Identity = Nothing
  , caseKernel = Just (KernelCase (InstructionLimit 4000) (Just (GuestAddress (fromIntegral stop))) Nothing Nothing Nothing [R1, R2, R3, R12, Lr, Pc, Cpsr] [] Nothing Nothing)
  }
  where
    body = assemble [0xee0d2f50, 0xe12fff1e]

main :: IO ()
main = do
  [runner] <- getArgs
  scratch <- getEnv "TEST_TMPDIR"
  symbols <- either fail pure (Agg.parseAggregateSymbols (BC.pack "00001100 00000008 T xm1_rtos_scheduler_save\n00001200 00000008 T xm1_other_body\n"))
  ownedStop <- either fail pure (dispatchStop False (Just symbols) Owned)
  path <- writeBatch (scratch </> "dispatch") [callCase "dispatch" ownedStop 0x1100, callCase "other" ownedStop 0x1200]
  seen <- newIORef M.empty
  foldObservedBatch runner path (\(CaseId label) observation -> modifyIORef' seen (M.insert label (nativeStatus observation, M.lookup Pc (nativeRegisters observation))))
  observed <- readIORef seen
  let checks =
        [ ("stock role stops at the stock dispatcher entry", dispatchStop False (Just symbols) Stock == Right 0x43640 && dispatchStop True (Just symbols) Stock == Right 0xd3640)
        , ("owned direct call stops at the linked dispatch body", M.lookup "dispatch" observed == Just (StopAddress, Just 0x1100))
        , ("owned call into another body is refused", fmap fst (M.lookup "other" observed) == Just UnsupportedInstruction)
        , ("unlinked dispatch body refused", isLeft (dispatchStop False (Just []) Owned))
        ]
      failed = [name | (name, False) <- checks]
  unless (null failed) (mapM_ putStrLn failed >> print observed >> exitFailure)
