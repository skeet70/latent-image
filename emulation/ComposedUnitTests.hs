{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE OverloadedStrings #-}

-- | A composed image binds only when its staged publications branch every unit row to the ELF's
-- unit functions; the guard covers the takeover bodies the modal trace does not; the stack and halt
-- readings classify guest bytes; a receipt binds only the DAT and image it ran.
module Main (main) where

import Control.Monad (unless)
import Data.Aeson (Value, encode, object, (.=))
import Data.Bits (shiftR)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import qualified Data.ByteString.Lazy as BL
import Data.Either (isLeft, isRight)
import Data.List (elemIndex)
import Data.Word (Word16, Word32, Word8)
import Emulation.ComposedUnit
import Emulation.Sha256 (sha256, sha256Hex)
import Emulation.WatchObservation (watchRangeBounds)
import qualified Replacement.Saclac.RenderUnit as Unit
import System.Directory (createDirectoryIfMissing, getTemporaryDirectory, removeDirectoryRecursive)
import System.Exit (exitFailure)
import System.FilePath ((</>))
import System.Posix.Process (getProcessID)

data Symbol = Symbol String Word32 Word32 Word8 Word16

data Section = Section String Word32 Word32 B.ByteString

-- | An ARM ET_EXEC with the given PROGBITS sections (from index 1), a symbol table and its strings.
elf :: [Section] -> [Symbol] -> B.ByteString
elf sections symbols = header <> body <> padding <> headers
 where
  word :: Int -> Word32 -> B.ByteString
  word bytes value = B.pack [fromIntegral (value `shiftR` (8 * index)) | index <- [0 .. bytes - 1]]
  names = B.concat [C.pack name <> "\0" | Symbol name _ _ _ _ <- symbols]
  strtab = "\0" <> names
  nameOffsets = scanl (+) 1 [fromIntegral (length name + 1) | Symbol name _ _ _ _ <- symbols]
  symtab = B.replicate 16 0 <> B.concat
    [ word 4 offset <> word 4 value <> word 4 size <> B.pack [info, 0] <> word 2 (fromIntegral index)
    | (offset, Symbol _ value size info index) <- zip nameOffsets symbols ]
  sectionNames = ["", ".symtab", ".strtab", ".shstrtab"] ++ [name | Section name _ _ _ <- sections]
  shstrtab = B.concat [C.pack name <> "\0" | name <- sectionNames]
  nameOffset name = maybe 0 (\position -> sum [length earlier + 1 | earlier <- take position sectionNames]) (elemIndex name sectionNames)
  contents = [bytes | Section _ _ _ bytes <- sections] ++ [symtab, strtab, shstrtab]
  offsets = scanl (+) 52 (map B.length contents)
  body = B.concat contents
  end = last offsets
  headerOffset = (end + 3) `div` 4 * 4
  padding = B.replicate (headerOffset - end) 0
  sectionCount = length sections
  symtabIndex = sectionCount + 1
  shstrIndex = sectionCount + 3
  entry fields = B.concat (map (word 4) fields)
  headers = B.replicate 40 0
    <> B.concat [ entry [fromIntegral (nameOffset name), 1, flags, address, fromIntegral offset, fromIntegral (B.length bytes), 0, 0, 4, 0]
                | (Section name flags address bytes, offset) <- zip sections offsets ]
    <> entry [fromIntegral (nameOffset ".symtab"), 2, 0, 0, fromIntegral (offsets !! sectionCount), fromIntegral (B.length symtab), fromIntegral symtabIndex + 1, 1, 4, 16]
    <> entry [fromIntegral (nameOffset ".strtab"), 3, 0, 0, fromIntegral (offsets !! (sectionCount + 1)), fromIntegral (B.length strtab), 0, 0, 1, 0]
    <> entry [fromIntegral (nameOffset ".shstrtab"), 3, 0, 0, fromIntegral (offsets !! (sectionCount + 2)), fromIntegral (B.length shstrtab), 0, 0, 1, 0]
  header = B.pack [0x7f, 0x45, 0x4c, 0x46, 1, 1, 1] <> B.replicate 9 0
    <> word 2 2 <> word 2 40 <> word 4 1 <> word 4 0 <> word 4 0 <> word 4 (fromIntegral headerOffset) <> word 4 0
    <> word 2 52 <> word 2 32 <> word 2 0 <> word 2 40 <> word 2 (fromIntegral (sectionCount + 4)) <> word 2 (fromIntegral shstrIndex)

textBase, dataBase :: Word32
textBase = 0x00a9b000
dataBase = 0x00bb0000

-- | Unit functions at their text addresses; `rb_modal_entry` is the 4-byte global entry.
unitFunctions :: [(String, Word32, Word32)]
unitFunctions =
  [ ("rb_modal_entry", 0x00a9b000, 4), ("rb_modal_dispatch", 0x00a9b010, 0x20), ("rb_modal_call_prehook", 0x00a9b030, 0x10)
  , ("rb_modal_call", 0x00a9b040, 0x10), ("rb_menu_engine_entry", 0x00a9b050, 8), ("rb_render_tree_entry", 0x00a9b060, 8)
  , ("rb_render_picker_entry", 0x00a9b070, 8), ("rb_render_pane_entry", 0x00a9b080, 8), ("rb_render_draw_root", 0x00a9b090, 8)
  , ("rb_render_frame_entry", 0x00a9b0a0, 8), ("rb_render_present", 0x00a9b0b0, 8), ("rb_render_present_d40094", 0x00a9b0c0, 8)
  , ("xm1_storage_store8", 0x00a9b0d8, 8) ]

stackBottom', stackLimit', stackTop', haltRecordAddress :: Word32
stackBottom' = dataBase
stackLimit' = dataBase + Unit.engineStackBand
stackTop' = stackLimit' + Unit.engineStackBytes
haltRecordAddress = stackTop'

imageElf :: [(String, Word32, Word32)] -> Word32 -> B.ByteString
imageElf functions band = elf
  [ Section ".text" 6 textBase (B.replicate 0xf0 0 <> B.concat (map littleWord frameWords))
  , Section ".data" 3 dataBase (B.replicate (fromIntegral (haltRecordAddress + 48 - dataBase)) 0) ]
  ([Symbol name address size 0x12 1 | (name, address, size) <- functions]
    ++ [ Symbol name (textBase + 0xf0 + 4 * index) 0 0 1 | (index, name) <- zip [0 ..] frameLabels ]
    ++ [ Symbol "rb_unit_halt_site" 0x00a9b0d0 0 0x10 1
       , Symbol "__rb_menu_engine_stack_bottom" stackBottom' 0 0x10 2
       , Symbol "__rb_menu_engine_stack_limit" (stackBottom' + band) 0 0x10 2
       , Symbol "__rb_menu_engine_stack_top" stackTop' 0 0x10 2
       , Symbol "rb_unit_halt_record" haltRecordAddress 24 0x11 2
       , Symbol "rb_unit_panic_record" (haltRecordAddress + 24) 24 0x11 2 ])
 where
  frameLabels = ["rb_render_frame_after_wait", "rb_render_frame_finish", "rb_render_frame_hand_off_return", "rb_render_frame_front_store"]
  frameWords = [0xe1a04000, 0xe1a00004, 0xe8bd8010, 0xe5c32160] :: [Word32]
  littleWord value = B.pack [fromIntegral (value `shiftR` (8 * index)) | index <- [0 .. 3 :: Int]]

goodElf :: B.ByteString
goodElf = imageElf unitFunctions Unit.engineStackBand

targetOf :: String -> Word32
targetOf name = case [address | (entry, address, _) <- unitFunctions, entry == name] of
  [address] -> address
  _ -> error ("no unit function " ++ name)

-- | The staged publications: one unrelated word, then each unit row's branch, with a replaced row's
-- values in its place.
publications :: (Unit.UnitRow -> Maybe [Value]) -> B.ByteString
publications replace = BL.toStrict (encode (unrelated : concatMap row Unit.unitRows))
 where
  unrelated = object ["address" .= (0x00ef8c1c :: Word32), "old" .= (1 :: Word32), "new" .= (2 :: Word32)]
  row unit = case replace unit of
    Just values -> values
    Nothing -> [publication unit (Unit.rowStock unit) (either error id (Unit.rowBranch unit (targetOf (Unit.rowTarget unit))))]

publication :: Unit.UnitRow -> Word32 -> Word32 -> Value
publication unit old new = object ["address" .= Unit.rowAddress unit, "old" .= old, "new" .= new]

check :: String -> Bool -> IO Bool
check label good = do
  putStrLn ((if good then "ok   " else "FAIL ") ++ label)
  pure good

-- | A receipt in ROOT whose binding and result name DAT bytes "composed DAT" and the image of `goodElf`.
receiptTests :: FilePath -> IO [Bool]
receiptTests root = do
  let staged = publications (const Nothing)
      image = either error id (bindComposedImage goodElf staged)
      otherElf = imageElf (unitFunctions ++ [("rb_other", 0x00a9b0e8, 4)]) Unit.engineStackBand
      binding = object ["dat_sha256" .= sha256Hex (sha256 "composed DAT"), "image" .= composedImageJson image]
      receipt = root </> "receipt"
      files = ComposedFiles (root </> "candidate.DAT") (root </> "saclac-image.elf") (root </> "publications.json")
  createDirectoryIfMissing True receipt
  B.writeFile (filesDat files) "composed DAT"
  B.writeFile (root </> "other.DAT") "another DAT"
  B.writeFile (filesElf files) goodElf
  B.writeFile (root </> "other.elf") otherElf
  B.writeFile (filesPublications files) staged
  BL.writeFile (receipt </> "e2e-composed-binding.json") (encode binding)
  BL.writeFile (receipt </> "e2e-result.json") (encode (object ["composed" .= binding]))
  accepted <- loadComposedReceipt files receipt
  otherDat <- loadComposedReceipt files {filesDat = root </> "other.DAT"} receipt
  otherImage <- loadComposedReceipt files {filesElf = root </> "other.elf"} receipt
  sequence
    [ check "a composed receipt binds the DAT, ELF and publications it ran" (accepted == Right image)
    , check "a composed receipt from another DAT refuses" (isLeft otherDat)
    , check "another ELF binds on its own" (isRight (bindComposedImage otherElf staged))
    , check "a composed receipt from another ELF refuses" (isLeft otherImage)
    ]

main :: IO ()
main = do
  let bound = bindComposedImage goodElf (publications (const Nothing))
      isRow address unit = Unit.rowAddress unit == address
      except address replacement = publications (\unit -> if isRow address unit then (: []) <$> replacement unit else Nothing)
      modalRow = case [unit | unit <- Unit.unitRows, Unit.rowAddress unit == 0x00bfb028] of
        [unit] -> unit
        _ -> error "no modal unit row"
      paint = B.concat (replicate (fromIntegral ((stackTop' - stackBottom') `div` 4)) (B.pack [0xa5, 0xc3, 0xc3, 0xa5]))
      stack = EngineStack stackBottom' stackLimit' stackTop' Unit.engineStackPaint
      writtenAt address = let offset = fromIntegral (address - stackBottom') in B.take offset paint <> B.pack [1, 2, 3, 4] <> B.drop (offset + 4) paint
      branchTo unit target = either error id (Unit.rowBranch unit target)
      record :: [Word32] -> B.ByteString
      record words' = B.concat [B.pack [fromIntegral (value `shiftR` (8 * index)) | index <- [0 .. 3 :: Int]] | value <- words']
  results <- sequence
    [ check "the staged unit rows bind to the ELF's unit functions" (either (const False) (const True) bound)
    , check "the guard covers the takeover bodies and leaves the modal body to the modal trace" $ case bound of
        Right image -> let ranges = map watchRangeBounds (composedGuarded image)
          in (0x00bf95cc, 0x00bf95f4) `elem` ranges && (0x01163f30, 0x01164e1c) `elem` ranges
            && (0x00bfb02c, 0x00bfb124) `notElem` ranges && length ranges == 6
        Left _ -> False
    , check "the image publishes the modal entry's branch to rb_modal_entry" $ case bound of
        Right image -> PublishedWord 0x00bfb028 (branchTo modalRow 0x00a9b000) `elem` composedPublishedWords image
        Left _ -> False
    , check "a modal publication branching past rb_modal_entry refuses"
        (isLeft (bindComposedImage goodElf (except 0x00bfb028 (\unit -> Just (publication unit 0xe92d4ff0 (branchTo unit 0x00a9b010))))))
    , check "a modal entry moved in the ELF refuses its staged publication"
        (isLeft (bindComposedImage (imageElf [if name == "rb_modal_entry" then (name, 0x00a9b0e0, 4) else row | row@(name, _, _) <- unitFunctions] Unit.engineStackBand)
          (publications (const Nothing))))
    , check "staged publications without the engine row refuse"
        (isLeft (bindComposedImage goodElf (publications (\unit -> if isRow 0x00bf95c8 unit then Just [] else Nothing))))
    , check "a unit row whose stock word differs refuses"
        (isLeft (bindComposedImage goodElf (except 0x011662a0 (\unit -> Just (publication unit 0 (branchTo unit (targetOf "rb_render_pane_entry")))))))
    , check "a call site retargeted to the other presenter refuses"
        (isLeft (bindComposedImage goodElf (except 0x00c32404 (\unit -> Just (publication unit (Unit.rowStock unit) (branchTo unit (targetOf "rb_render_present_d40094")))))))
    , check "an ELF without a unit function refuses"
        (isLeft (bindComposedImage (imageElf (filter (\(name, _, _) -> name /= "rb_render_draw_root") unitFunctions) Unit.engineStackBand) (publications (const Nothing))))
    , check "a 56-byte modal entry with the 4-byte entry's neighbours refuses"
        (isLeft (bindComposedImage (imageElf [if name == "rb_modal_entry" then (name, address, 56) else row | row@(name, address, _) <- unitFunctions] Unit.engineStackBand)
          (publications (const Nothing))))
    , check "an engine stack band other than the unit's refuses"
        (isLeft (bindComposedImage (imageElf unitFunctions (Unit.engineStackBand - 8)) (publications (const Nothing))))
    , check "an untouched stack keeps its band and reports no written word"
        (readEngineStack stack paint == Right (EngineStackReading True Nothing))
    , check "a word written above the limit is the stack's lowest written word"
        (readEngineStack stack (writtenAt (stackLimit' + 64)) == Right (EngineStackReading True (Just (stackLimit' + 64))))
    , check "a word written in the band breaks it"
        (readEngineStack stack (writtenAt (stackBottom' + 8)) == Right (EngineStackReading False (Just (stackBottom' + 8))))
    , check "a halt record with only its magic reports no halt"
        (readHaltRecord (record [0x4c484252, 0, 0, 0, 0, 0]) == Right Nothing)
    , check "a stored halt reports its class, caller and the halts after it"
        (readHaltRecord (record [0x4c484252, 2, 8, 0, 0x00bfa000, 3]) == Right (Just (HaltRecord 2 8 0 0x00bfa000 3)))
    , check "a halt record without its magic refuses" (isLeft (readHaltRecord (record [0, 0, 0, 0, 0, 0])))
    , check "a 20-byte read refuses" (isLeft (readHaltRecord (record [0x4c484252, 2, 8, 0, 0x00bfa000])))
    , check "a stored panic reports its location, caller and the panics after it"
        (readPanicRecord (record [0x4e504252, 0x00b01234, 268, 9, 0x00a9b100, 1])
          == Right (Just (PanicRecord 0x00b01234 268 9 0x00a9b100 1)))
    , check "a halt record is not a panic record" (isLeft (readPanicRecord (record [0x4c484252, 2, 8, 0, 0x00bfa000, 3])))
    ]
  temporary <- getTemporaryDirectory
  pid <- getProcessID
  let root = temporary </> ("composed-unit-tests-" ++ show pid)
  receipts <- receiptTests root
  removeDirectoryRecursive root
  unless (and (results ++ receipts)) exitFailure
  putStrLn ("composed unit tests passed: " ++ show (length results + length receipts))
