-- | A staged K7a FFBOOT's loader as the owned role of the S3a, S3b and S3c oracles: the whole loader with its in-place
-- task services, K5's bank body behind the helper stubs, and the counter pages the bodies write, which no
-- comparison reads.
module Replacement.RtosScheduler.Staged
  ( StagedLoader (..)
  , readStagedLoader
  , stagedCode
  , countRoutines
  , pageRegions
  , withoutPages
  , readBanks
  , bankRegion
  , tickTimer
  , stagedAcquires
  ) where

import qualified Data.ByteString as B
import Data.Word (Word32)
import Emulation.NativeObservation
import Emulation.OwnedCase (CaseRegion, Permission (ReadExecute, ReadOnly, ReadWrite), mkRegion)
import Emulation.SchedulerLockValue (AcquireSites, acquireSitesIn)
import qualified Replacement.RtosPlatform.Aggregate as Agg

data StagedLoader = StagedLoader
  { stagedLoaderBytes :: B.ByteString
  , stagedHelperBank :: Agg.BankImage
  }

-- | The staged side's loader from the FFBOOT at its load address, and K5's bank body.
readStagedLoader :: Agg.StagedSide -> FilePath -> FilePath -> IO StagedLoader
readStagedLoader side ffbootPath helperSymbolsPath = do
  ffboot <- B.readFile ffbootPath
  (_, bank) <- either fail pure . Agg.stagedHelpers side ffboot =<< B.readFile helperSymbolsPath
  pure (StagedLoader (stagedCode side ffboot) bank)

-- | The staged side's whole loader.
stagedCode :: Agg.StagedSide -> B.ByteString -> B.ByteString
stagedCode side = B.take (fromIntegral (Agg.sideLoaderBytes side)) . B.drop (fromIntegral (Agg.sideLoader side))

-- | Loader A's K7a count routines in K5's retired run, `[0x44810,0x449c0)`. Domain B's are in its bank body.
countRoutines :: Agg.StagedSide -> [(Word32, Word32)]
countRoutines side = [(0x44810, 0x1b0) | side == Agg.stagedSideA]

-- | `helper_progress` through `interrupt_progress` through the uncached alias.
pageBase, pageBytes :: Word32
pageBase = 0x40b20000
pageBytes = 0x1000

-- | The counter pages of both domains.
pageSpans :: [(RegionId, (Word32, Word32))]
pageSpans = [(RegionId "progress-pages", (pageBase, pageBytes)), (RegionId "domain-b-progress", Agg.domainBPages)]

pageRegions :: [CaseRegion]
pageRegions =
  [ mkRegion ident (GuestAddress (fromIntegral at)) (fromIntegral size) ReadWrite (B.replicate (fromIntegral size) 0)
  | (ident, (at, size)) <- pageSpans ]

-- | The observation without the page regions' bytes and without the writes into them.
withoutPages :: NativeObservation -> NativeObservation
withoutPages observation = observation
  { nativeMemory = [entry | entry@(ident, _) <- nativeMemory observation, ident `notElem` map fst pageSpans]
  , nativeKernel = fmap (\kernel -> kernel {observedOrder = fmap (filter outside) (observedOrder kernel)}) (nativeKernel observation)
  }
  where
    outside (OrderedWrite (Write (GuestAddress address) _) _) =
      and [address < fromIntegral at || address >= fromIntegral (at + size) | (_, (at, size)) <- pageSpans]
    outside _ = True

-- | The bank body each symbol table bounds ('Agg.stagedBank'), as (address, bytes) from the FFBOOT.
readBanks :: FilePath -> [FilePath] -> IO [(Word32, B.ByteString)]
readBanks ffbootPath tables = do
  ffboot <- B.readFile ffbootPath
  mapM (\table -> B.readFile table >>= either fail (\(Agg.BankImage at bytes) -> pure (at, bytes)) . Agg.stagedBank ffboot) tables

-- | The tick timer's count and reload words standing still, which K9's acquire reads while a word stays held.
tickTimer :: [CaseRegion]
tickTimer =
  [ mkRegion (RegionId "tick-timer") (GuestAddress 0xfff91000) 8 ReadOnly (B.replicate 8 0)
  , mkRegion (RegionId "tick-cell") (GuestAddress 0x400c0800) 4 ReadOnly (B.replicate 4 0) ]

-- | The acquire's call sites in a staged loader and bank bodies.
stagedAcquires :: Agg.StagedSide -> B.ByteString -> [(Word32, B.ByteString)] -> AcquireSites
stagedAcquires side loader banks = acquireSitesIn ((Agg.sideLoader side, loader) : banks)

bankRegion :: (Word32, B.ByteString) -> CaseRegion
bankRegion (at, bytes) = mkRegion (RegionId ("bank-" ++ show at)) (GuestAddress (fromIntegral at)) (B.length bytes) ReadExecute bytes
