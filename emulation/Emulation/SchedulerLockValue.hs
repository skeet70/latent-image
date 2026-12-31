{-# LANGUAGE GHC2021 #-}
-- | What a scheduler or object lock word holds. Stock's acquire stores 1; K9's stores its return address, so a word it
-- holds names the call site. The staged images keep domain B's acquire stock.
module Emulation.SchedulerLockValue
  ( AcquireSites
  , noAcquireSites
  , acquireSites
  , fromAcquireSites
  , acquireSitesIn
  , Holder (..)
  , holder
  , schedulerLocks
  , acquires
  , underStockValue
  ) where

import Data.Bits (shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.Set as S
import Data.Word (Word32)
import Emulation.NativeCase (Region (..))
import Emulation.NativeObservation (GuestAddress (..), KernelObservation (..), NativeObservation (..), Ordered (..), Write (..), WriteBytes (..), WriteValue (..), regionIdOf)
import Emulation.OwnedCase (CaseRegion (..), CaseSpec (..), readWordAt, word32le)

-- | Return addresses of the calls that reach a loader's acquire, `acquireEntries`.
newtype AcquireSites = AcquireSites (S.Set Word32)
  deriving (Eq, Show)

-- | Loader A's and loader B's acquire.
acquireEntries :: [Word32]
acquireEntries = [0x439d8, 0xd398c]

noAcquireSites :: AcquireSites
noAcquireSites = AcquireSites S.empty

acquireSites :: [Word32] -> AcquireSites
acquireSites = AcquireSites . S.fromList

fromAcquireSites :: AcquireSites -> [Word32]
fromAcquireSites (AcquireSites sites) = S.toAscList sites

-- | The sites in code images given as (load address, bytes): each `bl` to the acquire, and each `blx` of a register last
-- loaded from a context record's acquire slots, `+0xc` and `+0x18`, or from a lock record's, `+4`, with that record in r0.
acquireSitesIn :: [(Word32, B.ByteString)] -> AcquireSites
acquireSitesIn = AcquireSites . S.fromList . concatMap within
  where
    within (base, code) = [base + 4 * fromIntegral index + 4 | index <- [0 .. B.length code `div` 4 - 1], calls index]
      where
        wordAt index = readWordAt code (4 * index)
        calls index
          | word .&. 0x0f000000 == 0x0b000000 = base + 4 * fromIntegral index + 8 + signed ((word .&. 0xffffff) `shiftL` 2) `elem` acquireEntries
          | word .&. 0x0ffffff0 == 0x012fff30 = loadsAcquire (word .&. 0xf) [index - n | n <- [1 .. 12], index >= n]
          | otherwise = False
          where
            word = wordAt index
        -- `before` runs back from the call.
        loadsAcquire register before = case break (writes register) (map wordAt before) of
          (between, load : _)
            | load .&. 0x0ff00000 /= 0x05900000 -> False
            | load .&. 0xfff `elem` [0xc, 0x18] -> True
            | load .&. 0xfff == 4 -> passes ((load `shiftR` 16) .&. 0xf) between
          _ -> False
        -- Whether r0 at the call is the record the load read: moved from its base after the load, or the base itself.
        passes record between = case filter (writes 0) between of
          word : _ -> word .&. 0x0fffffff == 0x01a00000 .|. record
          [] -> record == 0
    signed value = if value .&. 0x2000000 /= 0 then value .|. 0xfc000000 else value
    -- A word load or a data-processing result into the register.
    writes register word =
      (word `shiftR` 12) .&. 0xf == register
        && (word .&. 0x0c100000 == 0x04100000 || (word .&. 0x0c000000 == 0 && word .&. 0x01800000 /= 0x01000000))

data Holder
  = Free
  | -- | Stock's value: core 1, or core 0 under a stock acquire.
    StockValue
  | -- | Core 0's acquire, by its call's return address.
    AcquiredAt Word32
  | -- | No acquire stores this.
    Unknown Word32
  deriving (Eq, Show)

holder :: AcquireSites -> Word32 -> Holder
holder (AcquireSites sites) value
  | value == 0 = Free
  | value == 1 = StockValue
  | value `S.member` sites = AcquiredAt value
  | otherwise = Unknown value

-- | The scheduler and object lock words of domains A and B. Each loader's acquire takes either domain's, through its own
-- context records.
schedulerLocks :: [Word32]
schedulerLocks = [0x400545c0, 0x400545c4, 0x400e4580, 0x400e4584]

-- | Whether an acquire on @core@ stores @value@: stock's 1, or on core 0 under K9, whose `sites` are not empty, one of
-- them.
acquires :: AcquireSites -> Int -> Word32 -> Bool
acquires sites core value
  | core == 0 && sites /= noAcquireSites = case holder sites value of
      AcquiredAt _ -> True
      _ -> False
  | otherwise = value == 1

-- | The observation with each call site held in one of `locks` read as stock's 1, in the write log and in the final bytes
-- of the spec's regions.
underStockValue :: AcquireSites -> [Word32] -> CaseSpec -> NativeObservation -> NativeObservation
underStockValue sites locks spec observation =
  observation {nativeKernel = fmap order (nativeKernel observation), nativeMemory = map region (nativeMemory observation)}
  where
    held value = case holder sites value of
      AcquiredAt _ -> True
      _ -> False
    order kernel = kernel {observedOrder = map stock <$> observedOrder kernel}
    stock item = case item of
      OrderedWrite write@(Write (GuestAddress address) (WriteBytes 4)) (WriteValue value)
        | fromIntegral address `elem` locks, held (fromIntegral value) -> OrderedWrite write (WriteValue 1)
      _ -> item
    region (ident, bytes) =
      ( ident
      , foldr replace bytes [fromIntegral lock - base | CaseRegion placed _ <- caseRegions spec, regionIdOf placed == ident, let base = fromInteger (baseAddress placed), lock <- locks, fromIntegral lock >= base, fromIntegral lock - base + 4 <= B.length bytes]
      )
    replace offset bytes
      | held (readWordAt bytes offset) = B.take offset bytes <> word32le 1 <> B.drop (offset + 4) bytes
      | otherwise = bytes
