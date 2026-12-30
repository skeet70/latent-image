-- | What owned settings loaded, against stock boots of the same day.
module Replacement.RootTask.SettingsWindows
  ( comparedWindows
  , ownedWindows
  , Difference (..)
  , compareSettings
  ) where

import qualified Data.ByteString as B
import Data.List (transpose)
import Data.Word (Word32, Word8)
import Replacement.RootTask.ReadRam (Window (..))

-- | The active settings bank (450 bytes, then 2 of the next bank), the settings header, and the area-2 rejection flag
-- with the live area-3 record.
comparedWindows :: [Window]
comparedWindows = map fst compared

-- | Each window and how many of its bytes are compared.
compared :: [(Window, Int)]
compared =
  [ (Window 0x0096cc64 248 "active settings bank, bytes 0 to 247", 248)
  , (Window 0x0096cd5c 204 "active settings bank, bytes 248 to 449", 202)
  , (Window 0x409c281c 32 "settings header", 32)
  , (Window 0x0089f834 56 "area-2 rejection flag, live area-3 record", 56) ]

-- | Owned state whose layout is not stock's.
ownedWindows :: [Window]
ownedWindows =
  [ Window 0x0089f8b4 248 "record store registration, bytes 0 to 247"
  , Window 0x0089f9ac 188 "record store registration, bytes 248 to 435"
  , Window 0x008e0080 12 "record store cache tags, access count" ]

data Difference = Difference {differenceAddress :: Word32, stockByte :: Word8, ownedByte :: Word8} deriving (Eq, Show)

-- | The bytes on which every stock pass agrees and an owned pass does not, with the number of bytes left out because
-- the stock passes disagree. Each pass is the `comparedWindows` in order, grouped by boot.
compareSettings :: [[[B.ByteString]]] -> [[B.ByteString]] -> Either String (Int, [Difference])
compareSettings stockBoots owned
  | length (filter (not . null) stockBoots) < 2 = Left "the mask needs passes of two stock boots"
  | null owned = Left "the owned boot has no pass"
  | any (/= map windowBytes comparedWindows) (map (map B.length) (stock ++ owned)) = Left "a pass lacks a settings window"
  | otherwise = Right (length [() | (_, expected : rest, _) <- rows, any (/= expected) rest],
      [Difference at expected found | (at, expected : rest, values) <- rows, all (== expected) rest, found <- take 1 (filter (/= expected) values)])
  where
    stock = concat stockBoots
    addresses = concat [[windowAddress w .. windowAddress w + fromIntegral count - 1] | (w, count) <- compared]
    bytes pass = concat [B.unpack (B.take count window) | ((_, count), window) <- zip compared pass]
    rows = zip3 addresses (transpose (map bytes stock)) (transpose (map bytes owned))
