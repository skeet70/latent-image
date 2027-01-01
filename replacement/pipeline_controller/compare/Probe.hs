{-# LANGUAGE OverloadedStrings #-}

-- | What the native comparisons share: the probe's sections and words, its report, and single-word faults.
module Probe (base, effective, faulted, hex, hexBytes, memory, ownedWords, probeExtent, symbol, wordsOf) where

import qualified ArmElf as E
import Data.Aeson (Value, withObject, (.:))
import Data.Aeson.Types (Parser, parseEither)
import Data.Bits (shiftL, testBit, xor, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.Char (digitToInt)
import Data.List (isInfixOf, sortOn)
import qualified Data.Text as T
import qualified Data.Text.Encoding as T
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.FileService.Native

-- | The first address of FFBOOT.
base :: Word32
base = 0x40000

hex :: Word32 -> String
hex word = showHex word ""

probeCode :: E.Elf -> [E.Section]
probeCode elf = [s | s <- E.elfSections elf, E.sectionAllocated s, E.sectionSize s > 0, E.sectionType s /= 8]

probeExtent :: E.Elf -> Extent
probeExtent elf = Extent (minimum (map E.sectionAddress (probeCode elf))) (maximum [E.sectionAddress s + E.sectionSize s | s <- probeCode elf])

memory :: Word32 -> Observation -> B.ByteString
memory at observation = maybe B.empty unhex (lookup (hexWord at) (observationMemory observation))
  where
    unhex ('0' : 'x' : text) = fromHex text
    unhex text = fromHex text

wordsOf :: B.ByteString -> [Word32]
wordsOf bytes = case B.unpack (B.take 4 bytes) of
  [a, b, c, d] -> (fromIntegral a .|. fromIntegral b `shiftL` 8 .|. fromIntegral c `shiftL` 16 .|. fromIntegral d `shiftL` 24) : wordsOf (B.drop 4 bytes)
  _ -> []

symbol :: E.Elf -> String -> IO Word32
symbol elf name = case [E.symbolValue s | s <- E.elfSymbols elf, E.symbolName s == name] of
  [at] -> pure (fromIntegral at)
  _ -> fail ("no single " ++ name)

-- | File offsets of the instructions of the owned functions.
ownedWords :: E.Elf -> [(Word32, Int)]
ownedWords elf =
  [ (at, fromIntegral (E.sectionOffset section) + fromIntegral (at - E.sectionAddress section))
  | s <- sortOn E.symbolValue (E.elfSymbols elf)
  , E.symbolName s == "xm1_owned" || "profile_geometry" `isInfixOf` E.symbolName s
  , let start = fromIntegral (E.symbolValue s)
  , at <- [start, start + 4 .. start + fromIntegral (E.symbolSize s) - 4]
  , section <- E.elfSections elf
  , E.sectionAllocated section, E.sectionType section /= 8
  , at >= E.sectionAddress section, at < E.sectionAddress section + E.sectionSize section ]

-- | A jump becomes no jump; any other word gets another register or another immediate in its last operand.
faulted :: Int -> B.ByteString -> B.ByteString
faulted offset bytes = B.take offset bytes <> new <> B.drop (offset + 4) bytes
  where
    old = B.take 4 (B.drop offset bytes)
    new | B.index old 3 .&. 0x0f == 0x0a = B.pack [0x00, 0x00, 0xa0, 0xe1]
        | otherwise = B.cons (B.head old `xor` 1) (B.drop 1 old)

-- | The instructions whose condition passed, from the runner's report of one case.
effective :: Value -> Either String [Word32]
effective = parseEither $ withObject "report" $ \report -> do
  extents <- report .: "runner" >>= (.: "executed") :: Parser [Value]
  concat <$> mapM (withObject "extent" (\extent -> do
    start <- read <$> extent .: "base"
    passedBits <- fromHex <$> extent .: "condition_passed"
    pure [start + 4 * fromIntegral index | index <- [0 .. 8 * B.length passedBits - 1], testBit (B.index passedBits (index `div` 8)) (index `mod` 8)])) extents

hexBytes :: T.Text -> B.ByteString
hexBytes text = fst (B.unfoldrN (B.length digits `div` 2) next 0)
  where
    digits = T.encodeUtf8 text
    next at = Just (16 * value (B.index digits at) + value (B.index digits (at + 1)), at + 2)
    value digit = if digit >= 0x61 then digit - 0x57 else digit - 0x30

fromHex :: String -> B.ByteString
fromHex = B.pack . pairs
  where
    pairs (a : b : rest) = fromIntegral (16 * digitToInt a + digitToInt b) : pairs rest
    pairs _ = []
