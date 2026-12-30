-- | The settings area on card prefixes: the bytes the firmware's tests expect, and what a used, torn or damaged slot reads as.
module Main (main) where

import CardArea
import Control.Monad (forM_, unless)
import Data.Bits (complement)
import qualified Data.ByteString as B
import Data.Either (isLeft)
import Replacement.FixedImage.Record (crc32)
import SdBootCard (cardGeometry, readCard, renderCard)

word :: Int -> B.ByteString
word value = B.pack [fromIntegral (value `div` 256 ^ i) | i <- [0 .. 3 :: Int]]

expect :: String -> Bool -> IO ()
expect name ok = unless ok (ioError (userError ("failed: " ++ name)))

right :: Either String a -> IO a
right = either (ioError . userError) pure

sectorsAt :: Int -> Int -> B.ByteString -> B.ByteString
sectorsAt first count = B.take (count * 512) . B.drop (first * 512)

over :: Int -> B.ByteString -> B.ByteString -> B.ByteString
over at new bytes = B.concat [B.take at bytes, new, B.drop (at + B.length new) bytes]

main :: IO ()
main = do
  number <- right (cardNumber (B.pack [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef]))
  other <- right (cardNumber (B.replicate 8 9))
  geometry <- right (cardGeometry 15126528)
  plain <- right (renderCard geometry [] [])
  card <- right (withArea number plain)
  -- `replacement/settings_file/src/tests.rs` pins the same CRCs.
  expect "the marker is the one the firmware reads" (B.drop 508 (sectorsAt 88 1 card) == B.pack [0xe1, 0xde, 0x81, 0x44])
  expect "the empty slots are the ones the firmware reads" (map (crc32 . (\first -> sectorsAt first 8 card)) [64, 112] == [0x4b46f119, 0xa2a1c68e])
  expect "only the marker and the two slots change" (B.length card == B.length plain
    && and [sectorsAt at 1 card == sectorsAt at 1 plain | at <- [0 .. 2047], at /= 88, at `notElem` ([64 .. 71] ++ [112 .. 119])])
  expect "the file system reads as before" (readCard card == readCard plain)
  expect "the area reports its number and unused slots" (readArea card == Just number && unused number (settingsSlots number card))
  expect "a card without the area has none" (readArea plain == Nothing)
  expect "an area that is not free is refused" (isLeft (withArea other card))
  expect "a number is eight bytes and not zero" (isLeft (cardNumber (B.replicate 8 0)) && isLeft (cardNumber (B.pack [1])))
  expect "a number's text has sixteen digits" (cardNumberText number == "0123456789abcdef")
  theirs <- right (withArea other plain)
  let settings = settingsSlots number
      flipped at bytes = over at (B.singleton (complement (B.index bytes at))) bytes
      isWhole state = case state of Whole {} -> True; _ -> False
  forM_ [64 .. 71] $ \sector -> do
    let damaged = flipped (sector * 512 + 17) card
        swapped = over (sector * 512) (sectorsAt sector 1 theirs) card
    expect "a changed byte makes the slot foreign" (slotA (settings damaged) == Foreign && isWhole (slotB (settings damaged)))
    expect "a sector of another card makes the slot foreign" (slotA (settings swapped) == Foreign)
    (unit, bytes) <- right (repair number (settings damaged))
    let repaired = over (fromIntegral (unitFirst unit) * 512) bytes damaged
    expect "repair makes both slots whole" (isWhole (slotA (settings repaired)) && isWhole (slotB (settings repaired))
      && outsideArea repaired == outsideArea card)
  -- The same check runs in the firmware, whose tests cover the kinds of tables.
  let starting at = over (0x1c6) (word at) card
  expect "a partition that starts in the area or before it leaves no area" (all ((== Nothing) . readArea . starting) [34, 63, 64, 127])
  expect "a partition that starts behind the area leaves it" (all ((== Just number) . readArea . starting) [128, 8192])
  expect "a volume without a table leaves no area" (readArea (over 0 (sectorsAt 2048 1 card) card) == Nothing)
  expect "the area is not laid out where a partition starts" (isLeft (withArea number (over 0x1c6 (word 100) plain)))
  expect "unused slots do not look used" (not (looksUsed card || looksUsed plain))
  expect "a used slot looks used without a marker" (looksUsed (over (88 * 512) (B.replicate 512 0) (over (112 * 512 + 16) (B.singleton 1) card)))
  expect "a slot that could not be read is foreign" (slotState number SettingsA B.empty == Foreign)
  expect "a slot at the other's place is foreign" (slotB (settings (over (112 * 512) (sectorsAt 64 8 card) card)) == Foreign)
  expect "two whole slots need no repair" (isLeft (repair number (settings card)))
  expect "two damaged slots cannot be repaired" (isLeft (repair number (settings (flipped (64 * 512) (flipped (112 * 512) card)))))
  putStrLn "card-area tests passed"
