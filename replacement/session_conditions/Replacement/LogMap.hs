-- | Whether stock's NAND operation log changed between two boots, from the block map stock builds in RAM at every
-- start-up (`0x6a9354`: 0x80 blocks from 0x380, 0x6c logical blocks, at 0x95dae0).
--
-- A log write first erases the log's four logical blocks, which unmaps them (`0x6fd1cc`), then programs them in the
-- order of the dump table 0xed4b68; each takes the lowest free block (`0x6fd06c`).
module Replacement.LogMap
  ( mapWindow
  , LogMap
  , LogBlock (..)
  , parseLogMap
  , logBlocks
  , freeBlocks
  , landingBlocks
  , Verdict (..)
  , Same (..)
  , Unknown (..)
  , compareMaps
  ) where

import Data.Bits (shiftL, testBit, (.|.))
import qualified Data.ByteString as B
import Data.List (sort, sortOn)
import qualified Data.Set as S
import Data.Word (Word16, Word32, Word8)
import Replacement.SessionConditions (Window (..))

mapWindow :: Window
mapWindow = Window 0x0095dae0 248 "NAND block map: header 0x380, 0x80, 0x6c; +0xc4 the operation log's four blocks; +0xe8 free blocks"

-- | The log's logical blocks 0x5a to 0x5d.
data LogBlock = Block5a | Block5b | Block5c | Block5d deriving (Eq, Ord, Show, Enum, Bounded)

-- | A physical block, counted from 0x380.
type Physical = Word8

data LogMap = LogMap
  { logBlocks :: [(LogBlock, Maybe Physical)]  -- ^ in logical order; an unmapped block holds no data
  , freeBlocks :: S.Set Physical
  } deriving (Eq, Show)

parseLogMap :: B.ByteString -> Either String LogMap
parseLogMap bytes
  | B.length bytes /= windowLength mapWindow = Left ("the read has " ++ show (B.length bytes) ++ " of " ++ show (windowLength mapWindow) ++ " bytes")
  | map word [0, 4, 8] /= [0x380, 0x80, 0x6c] = Left "the header is not 0x380, 0x80, 0x6c"
  | otherwise = do
      entries <- mapM entry [0 .. 0x6b]
      let used = [physical | Just physical <- entries]
          free = S.fromList [physical | physical <- [0 .. 0x7f], testBit (B.index bytes (0xe8 + fromIntegral physical `div` 8)) (fromIntegral physical `mod` 8)]
      if S.size (S.fromList used) /= length used || any (`S.member` free) used
        then Left "the map uses a block twice or lists a used block as free"
        else Right (LogMap (zip [minBound ..] (take 4 (drop 0x5a entries))) free)
  where
    word at = foldr (\i rest -> rest `shiftL` 8 .|. fromIntegral (B.index bytes (at + i))) 0 [0 .. 3] :: Word32
    entry logical = case fromIntegral (B.index bytes at) .|. fromIntegral (B.index bytes (at + 1)) `shiftL` 8 :: Word16 of
      0xffff -> Right Nothing
      physical | physical < 0x80 -> Right (Just (fromIntegral physical))
      _ -> Left ("logical block " ++ show logical ++ " maps outside the device")
      where at = 0x10 + 2 * logical :: Int

-- | Where a log write from this state would put each block, in logical order; nothing when it lacks four free blocks.
landingBlocks :: LogMap -> Maybe [(LogBlock, Physical)]
landingBlocks logMap = case sort (S.toList (freeBlocks logMap `S.union` S.fromList [physical | (_, Just physical) <- logBlocks logMap])) of
  a : b : c : d : _ -> Just (sortOn fst [(Block5c, a), (Block5d, b), (Block5a, c), (Block5b, d)])
  _ -> Nothing

data Verdict = NoCompletedWrite Same | Written | ErasedOrWritten | CannotTell Unknown deriving (Eq, Show)

-- | Why equal log blocks show that nothing was written.
data Same = StillUnmapped | WouldHaveMoved deriving (Eq, Show)

-- | Why equal log blocks show nothing.
data Unknown = LandsInPlace | NoRoom | FreeBlocksChanged deriving (Eq, Show)

compareMaps :: LogMap -> LogMap -> Verdict
compareMaps before after
  | unmapped = if logBlocks after == logBlocks before then NoCompletedWrite StillUnmapped else Written
  | logBlocks after /= logBlocks before = ErasedOrWritten
  | freeBlocks after /= freeBlocks before = CannotTell FreeBlocksChanged
  | otherwise = case landingBlocks before of
      Nothing -> CannotTell NoRoom
      Just landing | [(block, Just physical) | (block, physical) <- landing] == logBlocks before -> CannotTell LandsInPlace
                   | otherwise -> NoCompletedWrite WouldHaveMoved
  where unmapped = all ((== Nothing) . snd) (logBlocks before)
