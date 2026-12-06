-- | Command17 words a sender does not define, followed from the received message to the cell stores
-- they feed, so a stock-owned comparison masks those store bytes and nothing else.
--
-- Stock stores an undefined word into its cell; owned stores zero there (a declared correction). A
-- store byte is masked only when the latest Command17 before it came from a sender that does not
-- define the word feeding that cell and the byte is what that role stores from it: the message's
-- byte for stock, zero for owned. Each mark is consumed by its first matching store and every
-- Command17 replaces the marks of the one before.
module Replacement.Saclac.Command17Provenance
  ( Sender (..)
  , senderOf
  , defines
  , Role (..)
  , Seen (..)
  , command17Operation
  , cellWords
  , masked
  ) where

import Data.Bits (shiftL, (.|.))
import qualified Data.Map.Strict as M
import Data.Word (Word16, Word32, Word8)

data Sender = Reccont | Cleared | NullSource deriving (Eq, Show)

senderOf :: Word32 -> Maybe Sender
senderOf 0x00defa04 = Just Reccont
senderOf 0x00dc26d4 = Just Cleared
senderOf 0x00dc2694 = Just NullSource
senderOf _ = Nothing

defines :: Sender -> Int -> Bool
defines Reccont index = index < 10
defines Cleared index = index < 9
defines NullSource index = index < 3

data Role = StockRole | OwnedRole deriving (Eq, Show)

data Seen = Received Word16 [Word8] | Stored Integer Word8 | Unrelated deriving (Eq, Show)

command17Operation :: Word16
command17Operation = 0x3b17

-- | The group-20 shared cell each stored Command17 word feeds.
cellWords :: [(Int, Integer)]
cellWords = [(3, 0x009191a4), (4, 0x009191a8), (5, 0x009191ac), (6, 0x009191b0), (8, 0x009191b8), (9, 0x009191bc)]

-- | For each event, whether it is a store byte masked by Command17 provenance.
masked :: Role -> [Seen] -> [Bool]
masked role = go M.empty
  where
    go _ [] = []
    go marks (event : rest) = case event of
      Received operation payload | operation == command17Operation -> False : go (marksOf payload) rest
      Stored address byte | M.lookup address marks == Just byte -> True : go (M.delete address marks) rest
      _ -> False : go marks rest
    marksOf payload = case senderOf =<< wordAt payload 0 of
      Just sender -> M.fromList
        [ (cell + fromIntegral offset, expected)
        | (index, cell) <- cellWords, not (defines sender index)
        , offset <- [0 .. 3 :: Int], Just byte <- [byteAt payload (4 * index + offset)]
        , let expected = case role of StockRole -> byte; OwnedRole -> 0 ]
      Nothing -> M.empty
    byteAt payload at = case drop at payload of
      byte : _ -> Just byte
      [] -> Nothing
    wordAt payload index = case take 4 (drop (4 * index) payload) of
      [a, b, c, d] -> Just (fromIntegral a .|. (fromIntegral b `shiftL` 8) .|. (fromIntegral c `shiftL` 16) .|. (fromIntegral d `shiftL` 24))
      _ -> Nothing
