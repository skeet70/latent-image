{-# LANGUAGE OverloadedStrings #-}
module Replacement.RootTask.RtbWire
  ( Window(..), WindowRole(..), word, seal, highSeal, identityWindows, clockWindow, readWindows, readPlanValue
  , decodeChallenge
  ) where

import Data.Aeson (Value, object, (.=))
import Data.Bits ((.|.), xor)
import Data.ByteString (ByteString)
import qualified Data.ByteString as B
import Data.Word (Word32)
import qualified FujiAF.UpdateContainer as U
import Numeric (readHex, showHex)

data WindowRole = HighHeaderFirst | LowRows | HighRows | LowHeaderLast
  | BankIdentity | RootEntry | StockMarker | StockCallback | ChargerLeaf | FifoWriter | UsbClock
  deriving (Eq, Show)
data Window = Window { windowAddress :: Word32, windowLength :: Int, windowRole :: WindowRole }
  deriving (Eq, Show)

readWindows :: [Window]
readWindows = [Window 0x40ad0000 128 HighHeaderFirst]
  ++ chunks 0x00ad0080 LowRows
  ++ chunks 0x40ad0080 HighRows
  ++ [Window 0x00ad0000 128 LowHeaderLast]
  where
    chunks base role = [Window (base + fromIntegral (240 * index)) (if index == 25 then 144 else 240) role
                       | index <- [0 :: Int .. 25]]

identityWindows :: [Window]
identityWindows = [Window 0x40aca400 32 BankIdentity, Window 0x00aca420 16 RootEntry
  , Window 0x0072872c 120 StockMarker, Window 0x0069cc18 52 StockCallback
  , Window 0x006b5b40 8 ChargerLeaf, Window 0x0064c5e0 8 FifoWriter]

clockWindow :: Window
clockWindow = Window 0x400c0800 4 UsbClock

readPlanValue :: Value
readPlanValue = object ["windows" .= zipWith planWindow [0 :: Int ..] (identityWindows ++ readWindows ++ [clockWindow])]
  where
    planWindow index window = object
      [ "index" .= index
      , "address" .= ("0x" ++ pad (showHex (windowAddress window) ""))
      , "length" .= windowLength window
      , "purpose" .= show (windowRole window)
      ]
    pad digits = replicate (8 - length digits) '0' ++ digits

decodeChallenge :: String -> Either String ByteString
decodeChallenge text
  | length text /= 32 = Left "RTB3 challenge is not 16 bytes"
  | otherwise = B.pack <$> go text
  where
    go [] = Right []
    go (a : b : remaining) = case readHex [a, b] of
      [(byte, "")] -> (byte :) <$> go remaining
      _ -> Left "RTB3 challenge contains a non-hex byte"
    go _ = Left "RTB3 challenge has an incomplete byte"

word :: ByteString -> Int -> Word32
word bytes index = U.word32At bytes (4 * index)

seal :: Word32 -> [Word32] -> Word32
seal = foldl (\state value -> (state `xor` value) * 0x01000193)

highSeal :: Word32 -> Word32
highSeal value = value .|. 0x80000000
