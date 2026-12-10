{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE OverloadedStrings #-}

-- | The render unit a composed fixed image carries from boot (#176), bound from the image's bank ELF and
-- its staged `publications.json`: each unit row's published branch, the stock bodies the unit takes over,
-- the modal source, the engine stack and the halt record.
module Emulation.ComposedUnit
  ( ComposedImage
  , composedElfDigest
  , composedPublicationsDigest
  , composedGuarded
  , composedModal
  , composedEngineStack
  , composedHalt
  , composedSymbols
  , composedSettingsWriters
  , FrameSites (..)
  , composedFrame
  , composedPresentationSites
  , GuestMismatch (..)
  , composedGuestMismatch
  , PublishedWord (..)
  , composedPublishedWords
  , bindComposedImage
  , publishesUnit
  , composedImageJson
  , ComposedFiles (..)
  , loadComposedReceipt
  , EngineStack (..)
  , EngineStackReading (..)
  , readEngineStack
  , engineStackReadingJson
  , HaltSite (..)
  , HaltRecord (..)
  , readHaltRecord
  , haltRecordBytes
  , haltRecordJson
  , PanicRecord (..)
  , readPanicRecord
  , panicRecordJson
  ) where

import Control.Monad (forM, unless, when)
import qualified ArmElf as ELF
import Data.Aeson (Value (..), eitherDecodeStrict', object, withObject, (.:), (.=))
import Data.Aeson.Types (parseEither)
import Data.Bits (shiftL, (.|.))
import qualified Data.ByteString as B
import qualified Data.Set as S
import Data.Word (Word32)
import Numeric (showHex)
import Emulation.ModalObservation (ScopedModalSource, bindFixedModalSource, modalStockBody, ownedSettingsWriters, scopedModalLinkedSource, scopedModalSourceJson, stockSettingsWriters)
import Emulation.PresentationSites (PresentationInstruction (..), PresentationSites (..))
import Emulation.Sha256 (Sha256, sha256, sha256File, sha256Hex)
import Emulation.WatchObservation (WatchRange, watchAddress, watchAddressValue, watchRange, watchRangeBounds)
import qualified Replacement.Saclac.RenderUnit as Unit
import System.FilePath ((</>))

data ComposedImage = ComposedImage
  { composedElfDigest :: Sha256
  , composedPublicationsDigest :: Sha256
  , composedRows :: [BoundRow]
  -- | The unit's stock bodies no core may fetch, less the modal dispatcher body, which the modal trace reports.
  , composedGuarded :: [WatchRange]
  , composedModal :: ScopedModalSource
  , composedEngineStack :: EngineStack
  , composedHalt :: HaltSite
  , composedSymbols :: [(String, Word32)]
  -- | The stock property setter, then the image's storage store functions.
  , composedSettingsWriters :: [WatchRange]
  , composedFrame :: FrameSites
  }

-- | The owned frame step's branch at `0x006d7920` and its instructions the FujiMod presented-frame tracker
-- observes, each with the word it must hold: `mov r4, r0`, `mov r0, r4`, `pop {r4, pc}`, `strb r2, [r3, #0x160]`.
data FrameSites = FrameSites
  { framePublishedEnter :: Word32
  , frameAfterWait :: (Word32, Word32)
  , frameFinish :: (Word32, Word32)
  , frameHandOffReturn :: (Word32, Word32)
  , frameFrontStore :: (Word32, Word32)
  } deriving (Eq, Show)

-- | One image is another when it binds the same ELF and publications.
instance Eq ComposedImage where
  left == right = (composedElfDigest left, composedPublicationsDigest left) == (composedElfDigest right, composedPublicationsDigest right)

instance Show ComposedImage where
  show image = "ComposedImage " ++ sha256Hex (composedElfDigest image) ++ " " ++ sha256Hex (composedPublicationsDigest image)

data BoundRow = BoundRow
  { boundRow :: Unit.UnitRow
  , boundTarget :: Word32
  , boundWord :: Word32
  }

-- | A word the image publishes at boot and the guest must hold.
data PublishedWord = PublishedWord
  { publishedAddress :: Word32
  , publishedValue :: Word32
  } deriving (Eq, Show)

composedPublishedWords :: ComposedImage -> [PublishedWord]
composedPublishedWords image = [PublishedWord (Unit.rowAddress (boundRow row)) (boundWord row) | row <- composedRows image]

-- | The FujiMod presented-frame tracker's sites for the image's owned frame step.
composedPresentationSites :: ComposedImage -> PresentationSites
composedPresentationSites image = PresentationSites enter (site wait) (site finish) (site handOff) (site front)
 where
  FrameSites enter wait finish handOff front = composedFrame image
  site (pc, word) = PresentationInstruction pc word

-- | How a booted guest differs from the image it should carry.
data GuestMismatch
  = UnpublishedRows [Word32]
  | ModalSourceDiffers Word32
  deriving (Eq, Show)

-- | Reads the guest's unit-row words, then its modal code, through READ (address, byte count).
composedGuestMismatch :: (Word32 -> Int -> IO B.ByteString) -> ComposedImage -> IO (Maybe GuestMismatch)
composedGuestMismatch readGuest image = do
  unpublished <- fmap concat $ forM (composedPublishedWords image) $ \(PublishedWord address value) -> do
    bytes <- readGuest address 4
    pure [address | littleWord bytes /= value]
  if not (null unpublished) then pure (Just (UnpublishedRows unpublished)) else do
    let (start, bytes) = scopedModalLinkedSource (composedModal image)
        address = watchAddressValue start
    guest <- readGuest address (B.length bytes)
    pure (if guest == bytes then Nothing else Just (ModalSourceDiffers address))

-- | The engine stack's painted guard band `[bottom, limit)` below its stack `[limit, top)`.
data EngineStack = EngineStack
  { stackBottom :: Word32
  , stackLimit :: Word32
  , stackTop :: Word32
  , stackPaint :: Word32
  } deriving (Eq, Show)

-- | `rb_unit_halt_site` and the two keep-first records of the unit's terminal path.
data HaltSite = HaltSite
  { haltSite :: Word32
  , haltRecord :: Word32
  , haltPanicRecord :: Word32
  } deriving (Eq, Show)

data StagedPublication = StagedPublication Word32 Word32 Word32

bindComposedImage :: B.ByteString -> B.ByteString -> Either String ComposedImage
bindComposedImage elfBytes publicationsBytes = do
  elf <- ELF.parseElf elfBytes
  staged <- parsePublications publicationsBytes
  let symbols = S.toList (S.fromList [ (ELF.symbolName defined, ELF.symbolValue defined)
                                     | defined <- ELF.elfSymbols elf, not (null (ELF.symbolName defined)), ELF.symbolSection defined /= ELF.Undefined ])
      symbol name = case [value | (entry, value) <- symbols, entry == name] of
        [value] -> Right value
        [] -> Left ("the composed ELF lacks " ++ name)
        _ -> Left ("the composed ELF defines " ++ name ++ " more than once")
  rows <- forM Unit.unitRows $ \row -> do
    target <- symbol (Unit.rowTarget row)
    word <- Unit.rowBranch row target
    case [(old, new) | StagedPublication address old new <- staged, address == Unit.rowAddress row] of
      [(old, new)] | old == Unit.rowStock row && new == word -> pure (BoundRow row target word)
      [_] -> Left ("the staged publication at " ++ hex (Unit.rowAddress row) ++ " is not the unit row's branch to " ++ Unit.rowTarget row)
      _ -> Left ("the staged publications lack the unit row at " ++ hex (Unit.rowAddress row))
  bodies <- forM rows $ \row -> traverse (\(low, high) -> watchRange (watchAddress low) (watchAddress high)) (Unit.rowBody (boundRow row))
  modalWord <- case [boundWord row | (row, Just range) <- zip rows bodies, range == modalStockBody] of
    [word] -> Right word
    _ -> Left "not exactly one unit row takes over the modal dispatcher body"
  modal <- bindFixedModalSource elfBytes modalWord
  bottom <- symbol "__rb_menu_engine_stack_bottom"
  limit <- symbol "__rb_menu_engine_stack_limit"
  top <- symbol "__rb_menu_engine_stack_top"
  unless (bottom `mod` 4 == 0 && limit - bottom == Unit.engineStackBand && top - limit == Unit.engineStackBytes
      && bottom < limit && limit < top)
    (Left "the composed engine stack differs from the unit's band and stack sizes")
  site <- symbol "rb_unit_halt_site"
  record <- symbol "rb_unit_halt_record"
  panicRecord <- symbol "rb_unit_panic_record"
  frameEnter <- case [boundWord row | row <- rows, Unit.rowAddress (boundRow row) == 0x006d7920] of
    [word] -> Right word
    _ -> Left "no unit row publishes the frame step"
  let tracked name expected = do
        address <- symbol name
        unless (ELF.wordAt elf address == Just expected) (Left ("the composed " ++ name ++ " differs from its tracked instruction"))
        pure (address, expected)
  frame <- FrameSites frameEnter <$> tracked "rb_render_frame_after_wait" 0xe1a04000 <*> tracked "rb_render_frame_finish" 0xe1a00004
    <*> tracked "rb_render_frame_hand_off_return" 0xe8bd8010 <*> tracked "rb_render_frame_front_store" 0xe5c32160
  owned <- ownedSettingsWriters elfBytes
  pure ComposedImage
    { composedElfDigest = sha256 elfBytes
    , composedPublicationsDigest = sha256 publicationsBytes
    , composedRows = rows
    , composedGuarded = [range | Just range <- bodies, range /= modalStockBody]
    , composedModal = modal
    , composedEngineStack = EngineStack bottom limit top Unit.engineStackPaint
    , composedHalt = HaltSite site record panicRecord
    , composedSymbols = symbols
    , composedFrame = frame
    , composedSettingsWriters = stockSettingsWriters ++ owned
    }

-- | Whether the staged publications hold any of the unit's rows.
publishesUnit :: B.ByteString -> Either String Bool
publishesUnit publicationsBytes = do
  staged <- parsePublications publicationsBytes
  pure (or [address == Unit.rowAddress row | StagedPublication address _ _ <- staged, row <- Unit.unitRows])

parsePublications :: B.ByteString -> Either String [StagedPublication]
parsePublications bytes = do
  values <- eitherDecodeStrict' bytes :: Either String [Value]
  rows <- parseEither (mapM (withObject "publication" (\row ->
    StagedPublication <$> row .: "address" <*> row .: "old" <*> row .: "new"))) values
  let addresses = [address | StagedPublication address _ _ <- rows]
  when (S.size (S.fromList addresses) /= length addresses) (Left "the staged publications name one word twice")
  pure rows

composedImageJson :: ComposedImage -> Value
composedImageJson image = object
  [ "elf_sha256" .= sha256Hex (composedElfDigest image)
  , "publications_sha256" .= sha256Hex (composedPublicationsDigest image)
  , "rows" .= [ object [ "address" .= hex (Unit.rowAddress (boundRow row)), "stock" .= hex (Unit.rowStock (boundRow row))
                       , "target" .= Unit.rowTarget (boundRow row), "target_address" .= hex (boundTarget row)
                       , "word" .= hex (boundWord row) ]
              | row <- composedRows image ]
  , "guarded_bodies" .= map bounds (composedGuarded image)
  , "modal" .= scopedModalSourceJson (composedModal image)
  , "engine_stack" .= let stack = composedEngineStack image in object
      [ "bottom" .= hex (stackBottom stack), "limit" .= hex (stackLimit stack), "top" .= hex (stackTop stack)
      , "paint" .= hex (stackPaint stack) ]
  , "halt" .= let halt = composedHalt image in object
      ["site" .= hex (haltSite halt), "record" .= hex (haltRecord halt)]
  , "settings_writers" .= map bounds (composedSettingsWriters image)
  ]
 where
  bounds range = let (low, high) = watchRangeBounds range in [low, high]

data ComposedFiles = ComposedFiles
  { filesDat :: FilePath
  , filesElf :: FilePath
  , filesPublications :: FilePath
  } deriving (Eq, Show)

-- | The image FILES bind, when RECEIPT's `e2e-composed-binding.json` and its result's `composed` both name the
-- DAT's digest and that image.
loadComposedReceipt :: ComposedFiles -> FilePath -> IO (Either String ComposedImage)
loadComposedReceipt files receipt = do
  dat <- sha256File (filesDat files)
  elfBytes <- B.readFile (filesElf files)
  publicationsBytes <- B.readFile (filesPublications files)
  bindingBytes <- B.readFile (receipt </> "e2e-composed-binding.json")
  resultBytes <- B.readFile (receipt </> "e2e-result.json")
  pure $ do
    image <- bindComposedImage elfBytes publicationsBytes
    binding <- eitherDecodeStrict' bindingBytes
    recorded <- eitherDecodeStrict' resultBytes >>= parseEither (withObject "e2e result" (.: "composed"))
    unless (recorded == binding) (Left "the receipt's result and binding name different images")
    (bootedDat, boundImage) <- parseEither (withObject "composed binding" (\fields -> (,) <$> fields .: "dat_sha256" <*> fields .: "image")) binding
    unless (bootedDat == sha256Hex dat) (Left ("the receipt booted DAT " ++ bootedDat ++ ", not " ++ sha256Hex dat))
    unless (boundImage == composedImageJson image) (Left "the receipt bound an image other than this ELF and publications")
    pure image

-- | The stack's paint at a route's end: whether the band below the limit holds only paint, and the lowest
-- word in `[bottom, top)` that does not.
data EngineStackReading = EngineStackReading
  { stackBandIntact :: Bool
  , stackLowestWritten :: Maybe Word32
  } deriving (Eq, Show)

-- | BYTES is guest memory `[bottom, top)`.
readEngineStack :: EngineStack -> B.ByteString -> Either String EngineStackReading
readEngineStack stack bytes = do
  unless (B.length bytes == fromIntegral (stackTop stack - stackBottom stack)) (Left "engine stack read differs from its extent")
  let written = [ stackBottom stack + fromIntegral offset
                | offset <- [0, 4 .. B.length bytes - 4], littleWord (B.drop offset bytes) /= stackPaint stack ]
      lowest = case written of
        address : _ -> Just address
        [] -> Nothing
  pure (EngineStackReading (maybe True (>= stackLimit stack) lowest) lowest)

engineStackReadingJson :: EngineStack -> EngineStackReading -> Value
engineStackReadingJson stack reading = object
  [ "bottom" .= hex (stackBottom stack), "limit" .= hex (stackLimit stack), "top" .= hex (stackTop stack)
  , "band_intact" .= stackBandIntact reading
  , "lowest_written" .= fmap hex (stackLowestWritten reading)
  , "paint_above_limit_bytes" .= fmap (\address -> toInteger address - toInteger (stackLimit stack)) (stackLowestWritten reading)
  , "deepest_use_bytes" .= fmap (\address -> stackTop stack - address) (stackLowestWritten reading) ]

-- | `rb_unit_halt_record`: the magic `RBHL`, then the unit, halt class, argument and caller's lr of the first halt
-- (`rb_unit_halt` writes the unit last and never rewrites them), then the count of halts after it.
data HaltRecord = HaltRecord
  { haltUnit :: Word32
  , haltClass :: Word32
  , haltArgument :: Word32
  , haltCaller :: Word32
  , haltLater :: Word32
  } deriving (Eq, Show)

haltMagic :: Word32
haltMagic = 0x4c484252

-- | The guest record's bytes, the panic record's too.
haltRecordBytes :: Int
haltRecordBytes = 24

-- | BYTES is the guest's 24-byte record; `Nothing` when no halt stored into it (the unit word is never 0 after one).
readHaltRecord :: B.ByteString -> Either String (Maybe HaltRecord)
readHaltRecord bytes = do
  word <- recordWords haltMagic "RBHL" bytes
  pure (if word 1 == 0 then Nothing else Just (HaltRecord (word 1) (word 2) (word 3) (word 4) (word 5)))

haltRecordJson :: Maybe HaltRecord -> Value
haltRecordJson Nothing = Null
haltRecordJson (Just record) = object
  [ "unit" .= haltUnit record, "class" .= haltClass record, "argument" .= hex (haltArgument record)
  , "caller" .= hex (haltCaller record), "later_halts" .= haltLater record ]

-- | `rb_unit_panic_record`: the magic `RBPN`, then the address of the first panic's `core::panic::Location` (`rb_unit_panic` writes it
-- last; `0xffffffff` without a location), line, column and the handler's return address, then the count of panics
-- after it.
data PanicRecord = PanicRecord
  { panicLocation :: Word32
  , panicLine :: Word32
  , panicColumn :: Word32
  , panicCaller :: Word32
  , panicLater :: Word32
  } deriving (Eq, Show)

-- | BYTES is the guest's 24-byte record; `Nothing` when no panic stored into it.
readPanicRecord :: B.ByteString -> Either String (Maybe PanicRecord)
readPanicRecord bytes = do
  word <- recordWords 0x4e504252 "RBPN" bytes
  pure (if word 1 == 0 then Nothing else Just (PanicRecord (word 1) (word 2) (word 3) (word 4) (word 5)))

panicRecordJson :: Maybe PanicRecord -> Value
panicRecordJson Nothing = Null
panicRecordJson (Just record) = object
  [ "location" .= hex (panicLocation record), "line" .= panicLine record, "column" .= panicColumn record
  , "caller" .= hex (panicCaller record), "later_panics" .= panicLater record ]

recordWords :: Word32 -> String -> B.ByteString -> Either String (Int -> Word32)
recordWords magic name bytes = do
  unless (B.length bytes == haltRecordBytes) (Left ("the " ++ name ++ " record read is not 24 bytes"))
  let word index = littleWord (B.drop (4 * index) bytes)
  unless (word 0 == magic) (Left ("the guest record lacks its " ++ name ++ " magic"))
  pure word

littleWord :: B.ByteString -> Word32
littleWord bytes = foldr (\byte acc -> acc `shiftL` 8 .|. fromIntegral byte) 0 (B.unpack (B.take 4 bytes))

hex :: Word32 -> String
hex value = "0x" ++ replicate (8 - length digits) '0' ++ digits where digits = showHex value ""
