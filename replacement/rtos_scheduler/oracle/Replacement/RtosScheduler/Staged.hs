-- | A staged K7a FFBOOT's loader A as the owned role of the S3a, S3b and S3c oracles: the whole loader with its in-place
-- task services, K5's bank body behind the helper stubs, and the counter pages the bodies write, which no
-- comparison reads.
module Replacement.RtosScheduler.Staged
  ( StagedLoader (..)
  , readStagedLoader
  , countRoutines
  , pageRegion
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
import Numeric (readHex)
import qualified Replacement.RtosPlatform.Aggregate as Agg

data StagedLoader = StagedLoader
  { stagedLoaderBytes :: B.ByteString
  , stagedHelperBank :: Agg.BankImage
  }

-- | Loader A from the FFBOOT at its load address, as long as the pinned stock loader A, and K5's bank body between
-- `__k5_bank_start` and `__k5_bank_end` in the K5 link symbols.
readStagedLoader :: FilePath -> Int -> FilePath -> IO StagedLoader
readStagedLoader ffbootPath loaderBytes helperSymbolsPath = do
  ffboot <- B.readFile ffbootPath
  table <- readFile helperSymbolsPath
  let slice :: Word32 -> Word32 -> B.ByteString
      slice address size = B.take (fromIntegral size) (B.drop (fromIntegral address) ffboot)
      at name = [address | row <- lines table, [a, _, _, symbol] <- [words row], symbol == name, [(address, "")] <- [readHex a]]
  bank <- case (at "__k5_bank_start", at "__k5_bank_end") of
    ([low], [high]) | low < high -> pure (Agg.BankImage low (slice low (high - low)))
    _ -> fail "the K5 symbols do not bound one bank body"
  pure (StagedLoader (slice 0x40000 (fromIntegral loaderBytes)) bank)

-- | The K7a count routines in K5's retired run, `[0x44810,0x449c0)`.
countRoutines :: (Word32, Word32)
countRoutines = (0x44810, 0x1b0)

-- | `helper_progress` through `scheduler_progress` through the uncached alias.
pageBase, pageBytes :: Word32
pageBase = 0x40b20000
pageBytes = 0xc00

pageRegion :: CaseRegion
pageRegion = mkRegion (RegionId "progress-pages") (GuestAddress (fromIntegral pageBase)) (fromIntegral pageBytes) ReadWrite
  (B.replicate (fromIntegral pageBytes) 0)

-- | The observation without the page region's bytes and without the writes into it.
withoutPages :: NativeObservation -> NativeObservation
withoutPages observation = observation
  { nativeMemory = [entry | entry@(ident, _) <- nativeMemory observation, ident /= RegionId "progress-pages"]
  , nativeKernel = fmap (\kernel -> kernel {observedOrder = fmap (filter outside) (observedOrder kernel)}) (nativeKernel observation)
  }
  where
    outside (OrderedWrite (Write (GuestAddress address) _) _) = address < fromIntegral pageBase || address >= fromIntegral (pageBase + pageBytes)
    outside _ = True

-- | The bank body each symbol table bounds ('Agg.stagedBank'), as (address, bytes) from the FFBOOT.
readBanks :: FilePath -> [FilePath] -> IO [(Word32, B.ByteString)]
readBanks ffbootPath tables = do
  ffboot <- B.readFile ffbootPath
  mapM (\table -> B.readFile table >>= either fail (\(Agg.BankImage at bytes) -> pure (at, bytes)) . Agg.stagedBank ffboot) tables

-- | The tick timer's count and reload words standing still, which K9's acquire reads while a word stays held.
tickTimer :: CaseRegion
tickTimer = mkRegion (RegionId "tick-timer") (GuestAddress 0xfff91000) 8 ReadOnly (B.replicate 8 0)

-- | The acquire's call sites in a staged loader A and bank bodies.
stagedAcquires :: B.ByteString -> [(Word32, B.ByteString)] -> AcquireSites
stagedAcquires loader banks = acquireSitesIn ((0x40000, loader) : banks)

bankRegion :: (Word32, B.ByteString) -> CaseRegion
bankRegion (at, bytes) = mkRegion (RegionId ("bank-" ++ show at)) (GuestAddress (fromIntegral at)) (B.length bytes) ReadExecute bytes
