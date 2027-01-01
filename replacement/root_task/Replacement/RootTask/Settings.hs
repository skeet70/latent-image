-- | The owned settings units over their stock extents: the property service (`//replacement/property_service`, the public
-- entry form) and the record store (`//replacement/record_store_carrier`).
module Replacement.RootTask.Settings
  ( Stock (..)
  , propertyExtents
  , recordExtent
  , propertyPlaced
  , recordsPlaced
  , CodeMap (..)
  , codeMap
  , heldCodeMap
  , newReferences
  , newReferencesInto
  , propertyReferences
  , recordReferences
  , cardReadReferences
  , cardWriteReferences
  ) where

import qualified ArmElf as E
import Control.Monad (forM_, unless)
import Data.Bits (complement, shiftL, shiftR, xor, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.List (isPrefixOf, sortOn)
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import Data.Word (Word32)
import qualified FujiAF.UpdateContainer as U
import qualified Emulation.Sha256 as SHA
import Numeric (readHex, showHex)
import Replacement.PropertyService.Placement (Carrier (..), GuestAddress (..), Reference (..), ScanHit (..), ScanImage (..), hitListing, hitTarget, scanReferences)
import qualified Replacement.RecordStore.Carrier as Records
import Replacement.RootTask.InPlace (Placed (..), cardReadExtents, cardWriteExtent, settingsExtents)
import Replacement.RootTask.NandGuards (jump, wordAt)
import ServiceInventory (Image (..))

-- | The stock images at their guest bases.
data Stock = Stock {stockImage4 :: B.ByteString, stockImages :: [(ScanImage, Word32, B.ByteString)]}

propertyExtents :: [(Word32, Word32)]
propertyExtents = take 2 settingsExtents

recordExtent :: (Word32, Word32)
recordExtent = last settingsExtents

-- | @staged@ is the public stage's image 4: the linked service, two entry branches and traps in the retired bodies.
-- @symbols@ are the link's.
propertyPlaced :: B.ByteString -> B.ByteString -> B.ByteString -> Either String [Placed]
propertyPlaced image4 staged symbols = do
  panics <- address "rust_begin_unwind"
  violated <- address "xm1_settings_contract_violation"
  contract <- jump violated spare
  stopped <- patch (stop panics [0xe92d4800, 0xe1a0b00d, 0xeafffffe] 0x1d 505 ++ [(violated, 0xeafffffe, contract)] ++ stop spare (replicate 3 0xe7f000f0) 0x1d 43) staged
  placeExtents propertyExtents image4 stopped
  where
    spare = 0x62fbf0  -- the carrier's last three words, past the linked service
    address name = case [at | [at', _, _, symbol] <- map C.words (C.lines symbols), C.pack name `B.isSuffixOf` symbol, [(at, "")] <- [readHex (C.unpack at')]] of
      [at] -> Right at
      _ -> Left ("the link does not define one " ++ name)

-- | @sections@ are the link's allocated sections. The words of the extent outside them become traps.
recordsPlaced :: B.ByteString -> B.ByteString -> B.ByteString -> [(Word32, Word32)] -> Either String [Placed]
recordsPlaced image4 linked symbols sections = do
  staged <- Records.stageImage image4 linked symbols
  let gaps = [(at, 0, 0xe7f000f0) | at <- [fst recordExtent, fst recordExtent + 4 .. snd recordExtent - 4], not (any (\(low, high) -> low < at + 4 && at < high) sections)]
  stopped <- patch (gaps ++ stop 0x6ad690 [0xe92d4800, 0xe1a0b00d, 0xe320f001] 0x1e 409) staged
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

-- | Where a parent's links hold Thumb code, ARM code and data.
data CodeMap = CodeMap {thumbCode, armCode, linkedData :: [(Word32, Word32)]}

instance Semigroup CodeMap where
  CodeMap thumb arm content <> CodeMap thumb' arm' content' = CodeMap (thumb ++ thumb') (arm ++ arm') (content ++ content')

instance Monoid CodeMap where
  mempty = CodeMap [] [] []

-- | The map of a link whose allocated sections @boot@ holds, from its mapping symbols.
codeMap :: E.Elf -> B.ByteString -> Either String CodeMap
codeMap elf boot = case [s | s <- loaded elf, not (holds elf boot s)] of
  s : _ -> Left ("the parent does not hold the link's section " ++ E.sectionName s)
  [] -> Right (heldCodeMap elf boot)

-- | 'codeMap' without the words that a later image has changed.
heldCodeMap :: E.Elf -> B.ByteString -> CodeMap
heldCodeMap elf boot = CodeMap (marked "$t") (marked "$a") (marked "$d")
  where
    marked wanted = [extent | (kind, extent) <- mapped, kind == wanted]
    mapped = [(kind, part) | s <- loaded elf, (kind, extent) <- extents s, part <- if holds elf boot s then [extent] else heldParts s extent]
    heldParts s (low, high) =
      let cuts = [at | at <- [low .&. complement 3, (low .&. complement 3) + 4 .. high - 1], at + 4 <= E.sectionAddress s + E.sectionSize s, wordAt boot at /= wordAt (E.elfBytes elf) (at - E.sectionAddress s + E.sectionOffset s)]
      in [(from, to) | (from, to) <- zip (low : map (+ 4) cuts) (cuts ++ [high]), from < to]
    marks = sortOn snd [(take 2 (E.symbolName s), E.symbolValue s) | s <- E.elfSymbols elf, any (`isPrefixOf` E.symbolName s) ["$t", "$a", "$d"]]
    extents s
      | not (E.sectionExecutable s) = [("$d", (E.sectionAddress s, end))]
      | otherwise = [(kind, (at, next)) | ((kind, at), next) <- zip inside (drop 1 (map snd inside) ++ [end])]
      where
        end = E.sectionAddress s + E.sectionSize s
        inside = [mark | mark@(_, at) <- marks, at >= E.sectionAddress s, at < end]

loaded :: E.Elf -> [E.Section]
loaded elf = [s | s <- E.elfSections elf, E.sectionAllocated s, E.sectionType s == 1, E.sectionSize s > 0]

holds :: E.Elf -> B.ByteString -> E.Section -> Bool
holds elf boot s = cut boot (E.sectionAddress s) == cut (E.elfBytes elf) (E.sectionOffset s)
  where cut bytes low = B.take (fromIntegral (E.sectionSize s)) (B.drop (fromIntegral low) bytes)

-- | References from @boot@ into a unit's regions that stock's images do not make at the same place, other than to the
-- unit's entries. Each site is read as what @known@ says it is, elsewhere as both ARM and Thumb. A word that is not
-- 4-aligned is not counted as an address, and an address the code computes from a base outside the regions is missed.
newReferences :: [Carrier] -> [GuestAddress] -> CodeMap -> Stock -> B.ByteString -> [String]
newReferences regions = newReferencesInto regions (\at -> or [low <= at && at < high | Carrier (GuestAddress low) (GuestAddress high) <- regions])

-- | 'newReferences' into the addresses @member@ holds, all of which lie in @spans@.
newReferencesInto :: [Carrier] -> (Word32 -> Bool) -> [GuestAddress] -> CodeMap -> Stock -> B.ByteString -> [String]
newReferencesInto spans member entries known stock boot =
  [ hitListing hit | span' <- spans, hit <- scanReferences span' images S.empty, let GuestAddress target = hitTarget hit
  , member target, hitReference hit /= WordInto || target .&. 3 == 0
  , GuestAddress target `notElem` entries, not (inRegions (hitSite hit)), let GuestAddress site = hitSite hit, not (site `within` thumb), hitReference hit == WordInto || not (site `within` content), (site, target) `notElem` reviewedSites, not (asStock (hitReference hit) site) ]
  ++ [ "the font at " ++ hex fontStart ++ " is not stock's" | SHA.sha256Hex (SHA.sha256 (cut fontStart fontEnd)) /= "28cc50c8d3acb34b7c5c6b023414b24e124cc103062dadae3cd10b30a3d620d8" ]
  ++ [ "Thumb " ++ hex site ++ " refers to " ++ hex target | (site, target, keepsThumb) <- thumbReferences 0xaca400 (cut 0xaca400 0xbf1a00)
     , inRegions (GuestAddress target), not (inRegions (GuestAddress site)), not (site `within` arm || site `within` content), site `S.member` starts || not (site `within` thumb), keepsThumb || GuestAddress target `notElem` entries, (site, target) `notElem` reviewedSites ]
  where
    images = [(ScanPlain, Image (hex low) "" low (cut low high)) | (low, high) <- [(0, 0x40000), (0x37bac8, fontStart), (fontEnd, 0x61c400), (0xaca400, 0xbf1a00)]] ++ [(label, Image (show label) "" base (cut base (base + fromIntegral (B.length bytes)))) | (label, base, bytes) <- stockImages stock]
    (fontStart, fontEnd) = (0x3bc000, 0x438fd4)  -- FDL glyph data
    cut :: Word32 -> Word32 -> B.ByteString
    cut low high = B.take (fromIntegral (high - low)) (B.drop (fromIntegral low) boot)
    held = M.fromList [(base, bytes) | (_, base, bytes) <- stockImages stock]
    -- A pair is stock's when both its halves are.
    asStock reference site = all (\at -> stockWord at == Just (wordAt boot at)) (case reference of
      MovPairInto _ -> [site, site + 4 .. site + 32]
      _ -> [site])
    stockWord at = case M.lookupLE at held of
      Just (base, bytes) | at - base + 4 <= fromIntegral (B.length bytes) -> Just (wordAt bytes (at - base))
      _ -> Nothing
    thumb = M.fromList (thumbCode known)
    arm = M.fromList (armCode known)
    content = M.fromList (linkedData known)
    -- A Thumb instruction is 4 bytes long when its first halfword is 0xe800 or above.
    starts = S.fromDistinctAscList (concatMap (\(low, high) -> takeWhile (< high) (iterate (\at -> if fromIntegral (B.index boot (fromIntegral at + 1)) >= (0xe8 :: Word32) then at + 4 else at + 2) low)) (M.toAscList thumb))
    site `within` extents = maybe False ((site <) . snd) (M.lookupLE site extents)
    inRegions (GuestAddress at) = member at

-- | Sites and the values read there that are not references: a property's table row, a literal of the file service,
-- rows of the file service's halfword table, three rows of the renderer's screen table, the NAND guard's ARM `dcimvac`, and the witness's `dsb` with half of the branch after it, on KD2, RT1 and MENU1.
reviewedSites :: [(Word32, Word32)]
reviewedSites = [(0x62ef94, 0xb0f3e8), (0xae57c8, 0xafe7ca), (0xaec974, 0xb000b4), (0xaec9bc, 0x8c0050), (0xaec9e0, 0xf00110), (0xaec9e8, 0xf40114), (0xaeca24, 0x12c014c), (0xaeca28, 0x1300150), (0xaeca2c, 0x1340154), (0xaeca30, 0x1380158), (0xaeca34, 0x13c015c), (0xaeca38, 0x1400160), (0xaeca3c, 0x1440164)
  , (0xb024dc, 0x1390000), (0xb024e0, 0xc424e8), (0xb026e0, 0x13c0000), (0xaefc00, 0xf3f702), (0xb25eae, 0x8a5d22), (0xb25e76, 0x8a5cea), (0xb25e8a, 0x8a5cf8)]

-- | Every halfword read as a Thumb-2 @BL@, @BLX@, @B.W@ or the @MOVW@ of a pair whose @MOVT@ follows within 16 halfwords:
-- site, target, and whether it enters the target in Thumb state.
thumbReferences :: Word32 -> B.ByteString -> [(Word32, Word32, Bool)]
thumbReferences base bytes = concatMap at [0 .. B.length bytes `div` 2 - 2]
  where
    half :: Int -> Word32
    half index = fromIntegral (B.index bytes (2 * index)) .|. fromIntegral (B.index bytes (2 * index + 1)) `shiftL` 8
    at index = [(site, target, keepsThumb) | (target, keepsThumb) <- branch ++ [(target, False) | target <- pair]]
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
          (0xf000, 0xd000) -> [(site + 4 + offset, True)]
          (0xf000, 0x9000) -> [(site + 4 + offset, True)]
          (0xf000, 0xc000) | bit second 0 == 0 -> [(((site + 4) .&. complement 3) + offset, False)]
          _ -> []
        pair = take 1
          [ immediate later (index + 1 + step) | moves 0xf240 index, step <- [1 .. 16], index + step + 1 < B.length bytes `div` 2
          , let later = half (index + step), later .&. 0xfbf0 == 0xf2c0, register (index + step) == register index, half (index + step + 1) .&. 0x8000 == 0 ]
        moves opcode place = half place .&. 0xfbf0 == opcode && half (place + 1) .&. 0x8000 == 0
        register place = (half (place + 1) `shiftR` 8) .&. 15
        value high low = (high .&. 15) `shiftL` 12 .|. bit high 10 `shiftL` 11 .|. ((low `shiftR` 12) .&. 7) `shiftL` 8 .|. (low .&. 0xff)
        immediate later place = value later (half place) `shiftL` 16 .|. value first second

propertyReferences, recordReferences, cardReadReferences, cardWriteReferences :: CodeMap -> Stock -> B.ByteString -> [String]
propertyReferences = newReferences [Carrier (GuestAddress low) (GuestAddress high) | (low, high) <- propertyExtents] [GuestAddress 0x61e110, GuestAddress 0x624694]
recordReferences = newReferences Records.retiredRegions Records.entryAddresses
cardReadReferences = newReferences [Carrier (GuestAddress low) (GuestAddress high) | (low, high) <- cardReadExtents] [GuestAddress 0x6f4910]
cardWriteReferences = newReferences [Carrier (GuestAddress (fst cardWriteExtent)) (GuestAddress (snd cardWriteExtent))] [GuestAddress 0x6f45d4]

image4Base :: Word32
image4Base = 0x61c400

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""
