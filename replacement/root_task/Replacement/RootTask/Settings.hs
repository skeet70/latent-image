-- | The owned settings units over their stock extents: the property service (`//replacement/property_service`, the public
-- entry form) and the record store (`//replacement/record_store_carrier`).
module Replacement.RootTask.Settings
  ( Stock (..)
  , propertyExtents
  , recordExtent
  , propertyPlaced
  , recordsPlaced
  , newReferences
  , propertyReferences
  , recordReferences
  ) where

import Control.Monad (forM_, unless)
import Data.Bits (complement, shiftL, shiftR, xor, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import Data.Word (Word32)
import qualified FujiAF.UpdateContainer as U
import Numeric (showHex)
import Replacement.PropertyService.Placement (Carrier (..), GuestAddress (..), Reference (..), ScanHit (..), ScanImage (..), hitListing, hitTarget, scanReferences)
import qualified Replacement.RecordStore.Carrier as Records
import Replacement.RootTask.InPlace (Placed (..), settingsExtents)
import Replacement.RootTask.NandGuards (jump, wordAt)
import ServiceInventory (Image (..))

-- | The stock images at their guest bases.
data Stock = Stock {stockImage4 :: B.ByteString, stockImages :: [(ScanImage, Word32, B.ByteString)]}

propertyExtents :: [(Word32, Word32)]
propertyExtents = take 2 settingsExtents

recordExtent :: (Word32, Word32)
recordExtent = last settingsExtents

-- | @staged@ is the public stage's image 4: the linked service, two entry branches and traps in the retired bodies.
propertyPlaced :: B.ByteString -> B.ByteString -> Either String [Placed]
propertyPlaced image4 staged = do
  contract <- jump 0x62e01c spare
  stopped <- patch (stop 0x62d100 [0xe92d4800, 0xe1a0b00d, 0xeafffffe] 0x1d 505 ++ [(0x62e01c, 0xeafffffe, contract)] ++ stop spare (replicate 3 0xe7f000f0) 0x1d 43) staged
  placeExtents propertyExtents image4 stopped
  where spare = 0x62fbf0  -- the carrier's last three words, past the linked service

recordsPlaced :: B.ByteString -> B.ByteString -> B.ByteString -> Either String [Placed]
recordsPlaced image4 linked symbols = do
  staged <- Records.stageImage image4 linked symbols
  stopped <- patch (stop 0x6ad690 [0xe92d4800, 0xe1a0b00d, 0xe320f001] 0x1e 409) staged
  placeExtents [recordExtent] image4 stopped

-- | An owned panic in place of a loop: its first three words, with the unit id and source line it reports.
stop :: Word32 -> [Word32] -> Word32 -> Word32 -> [(Word32, Word32, Word32)]
stop at old unit line = zip3 [at, at + 4 ..] old
  [0xe3001000 .|. (line .&. 0xf000) `shiftL` 4 .|. (line .&. 0xfff), 0xe3a00000 .|. unit, 0xef57544e]  -- movw r1, #line; mov r0, #unit; svc

patch :: [(Word32, Word32, Word32)] -> B.ByteString -> Either String B.ByteString
patch changes image = do
  forM_ changes $ \(at, old, _) -> unless (wordAt image (at - image4Base) == old) (Left ("the linked unit differs at " ++ hex at))
  pure (foldl (\bytes (at, _, new) -> let o = fromIntegral (at - image4Base) in B.concat [B.take o bytes, U.putWord32 new, B.drop (o + 4) bytes]) image changes)

placeExtents :: [(Word32, Word32)] -> B.ByteString -> B.ByteString -> Either String [Placed]
placeExtents extents image4 staged = do
  unless (B.length staged == B.length image4 && outside staged == outside image4) (Left "the staged image differs from stock outside the unit's extents")
  pure [Placed low (slice image4 low high) (slice staged low high) | (low, high) <- extents]
  where
    slice bytes low high = B.take (fromIntegral (high - low)) (B.drop (fromIntegral (low - image4Base)) bytes)
    outside bytes = [slice bytes low high | (low, high) <- zip (image4Base : map snd extents) (map fst extents ++ [image4Base + fromIntegral (B.length image4)])]

-- | References from @boot@ into a unit's regions that stock's images do not make at the same place, other than to the
-- unit's entries. A word that is not 4-aligned is not counted as an address.
newReferences :: [Carrier] -> [GuestAddress] -> Stock -> B.ByteString -> [String]
newReferences regions entries stock boot =
  [ hitListing hit | region <- regions, hit <- scanReferences region images S.empty, let GuestAddress target = hitTarget hit
  , hitReference hit /= WordInto || target .&. 3 == 0
  , GuestAddress target `notElem` entries, not (inRegions (hitSite hit)), let GuestAddress site = hitSite hit, (site, target) `notElem` reviewedSites, stockWord (hitSite hit) /= Just (hitWord hit) ]
  ++ [ "Thumb " ++ hex site ++ " refers to " ++ hex target | (site, target) <- thumbReferences 0xaca400 (cut 0xaca400 0xbf1a00)
     , inRegions (GuestAddress target), GuestAddress target `notElem` entries, (site, target) `notElem` reviewedSites ]
  where
    images = (ScanPlain, Image "bank" "" 0xaca400 (cut 0xaca400 0xbf1a00)) : [(label, Image (show label) "" base (cut base (base + fromIntegral (B.length bytes)))) | (label, base, bytes) <- stockImages stock]
    cut :: Word32 -> Word32 -> B.ByteString
    cut low high = B.take (fromIntegral (high - low)) (B.drop (fromIntegral low) boot)
    held = M.fromList [(base, bytes) | (_, base, bytes) <- stockImages stock]
    stockWord (GuestAddress at) = case M.lookupLE at held of
      Just (base, bytes) | at - base + 4 <= fromIntegral (B.length bytes) -> Just (wordAt bytes (at - base))
      _ -> Nothing
    inRegions (GuestAddress at) = or [low <= at && at < high | Carrier (GuestAddress low) (GuestAddress high) <- regions]

-- | Sites and the values read there that are not references: a halfword table's row, and two halves of ARM instructions
-- in the witness.
reviewedSites :: [(Word32, Word32)]
reviewedSites = [(0xaec9bc, 0x8c0050), (0xb25eae, 0x8a5d22)]

-- | Every halfword read as a Thumb-2 @BL@, @BLX@, @B.W@ or the @MOVW@ of a pair whose @MOVT@ follows within 16 halfwords.
thumbReferences :: Word32 -> B.ByteString -> [(Word32, Word32)]
thumbReferences base bytes = concatMap at [0 .. B.length bytes `div` 2 - 2]
  where
    half :: Int -> Word32
    half index = fromIntegral (B.index bytes (2 * index)) .|. fromIntegral (B.index bytes (2 * index + 1)) `shiftL` 8
    at index = [(site, target) | target <- branch ++ pair]
      where
        site = base + 2 * fromIntegral index
        first = half index
        second = half (index + 1)
        bit word place = (word `shiftR` place) .&. 1
        sign = bit first 10
        joined place = 1 - (bit second place `xor` sign)
        offset = (if sign == 1 then 0xff000000 else 0) .|. joined 13 `shiftL` 23 .|. joined 11 `shiftL` 22
          .|. (first .&. 0x3ff) `shiftL` 12 .|. (second .&. 0x7ff) `shiftL` 1
        branch = case (first .&. 0xf800, second .&. 0xd000) of
          (0xf000, 0xd000) -> [site + 4 + offset]
          (0xf000, 0x9000) -> [site + 4 + offset]
          (0xf000, 0xc000) | bit second 0 == 0 -> [((site + 4) .&. complement 3) + offset]
          _ -> []
        pair = take 1
          [ immediate later (index + 1 + step) | moves 0xf240 index, step <- [1 .. 16], index + step + 1 < B.length bytes `div` 2
          , let later = half (index + step), later .&. 0xfbf0 == 0xf2c0, register (index + step) == register index, half (index + step + 1) .&. 0x8000 == 0 ]
        moves opcode place = half place .&. 0xfbf0 == opcode && half (place + 1) .&. 0x8000 == 0
        register place = (half (place + 1) `shiftR` 8) .&. 15
        value high low = (high .&. 15) `shiftL` 12 .|. bit high 10 `shiftL` 11 .|. ((low `shiftR` 12) .&. 7) `shiftL` 8 .|. (low .&. 0xff)
        immediate later place = value later (half place) `shiftL` 16 .|. value first second

propertyReferences, recordReferences :: Stock -> B.ByteString -> [String]
propertyReferences = newReferences [Carrier (GuestAddress low) (GuestAddress high) | (low, high) <- propertyExtents] [GuestAddress 0x61e110, GuestAddress 0x624694]
recordReferences = newReferences Records.retiredRegions Records.entryAddresses

image4Base :: Word32
image4Base = 0x61c400

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""
