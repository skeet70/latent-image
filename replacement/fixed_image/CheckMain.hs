{-# LANGUAGE LambdaCase #-}
{-# LANGUAGE OverloadedStrings #-}
module Main where

import qualified A32
import qualified ArmElf as E
import qualified BankAllowlist as A
import qualified CallbackStacks as C
import Control.Monad (forM, forM_, unless)
import Data.Aeson (eitherDecodeStrict', encode, object, (.=))
import qualified Data.Aeson.Key as K
import Data.Aeson.Types (parseEither)
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import Data.Bits (shiftL, shiftR, (.&.))
import Data.Int (Int32)
import Data.List (partition, sortOn)
import Data.Word (Word32)
import qualified EngineStack as S
import qualified FujiAF.Host as H
import Replacement.FixedImage.Layout
import Replacement.FixedImage.Record
import System.Environment (getArgs)
import Text.Read (readMaybe)

newtype EntryName = EntryName String
newtype OwnedStackBudget = OwnedStackBudget Word32

readTable :: FilePath -> IO S.StackTable
readTable file = do
  bytes <- H.readRegularWith (pure ()) False 0x100000 file
  either H.failH pure (eitherDecodeStrict' bytes >>= parseEither S.parseStackTable)

fixedSections :: E.Elf -> ([E.Section], [E.Section])
fixedSections elf = partition (\section -> sectionEnd section <= toInteger imageBase || E.sectionAddress section >= imageLimit)
  (sortOn E.sectionAddress (filter E.sectionAllocated (E.elfSections elf)))

sectionEnd :: E.Section -> Integer
sectionEnd section = toInteger (E.sectionAddress section) + toInteger (E.sectionSize section)

inCode :: [E.Section] -> Word32 -> Bool
inCode code address = any (\section -> E.sectionAddress section <= address && toInteger address < sectionEnd section) code

inventory :: Maybe S.StackTable -> FilePath -> String -> FilePath -> IO ()
inventory table elfPath root output = do
  bytes <- H.readRegularWith (pure ()) False 0x2000000 elfPath
  elf <- either H.failH pure (E.parseElf bytes)
  digest <- H.sha256 bytes
  let inside = inCode (filter E.sectionExecutable (snd (fixedSections elf)))
  sites <- either (H.failH . show) pure (S.stackEdges elf inside table root)
  B.writeFile output (L.toStrict (encode (object
    ["elf_sha256" .= digest, "root" .= root, "sites" .=
      [object ["symbol" .= S.transferSymbol site, "offset" .= S.transferOffset site
              , "address" .= S.transferAddress site, "word" .= S.transferWord site
              , "register" .= A32.regName (S.transferRegister site), "links" .= S.transferLinks site]
      | site <- S.inventoryRegisters sites]
    ,"direct_retained_sites" .= [object ["address" .= S.directAddress site, "target" .= S.directTarget site]
                                | site <- S.inventoryDirect sites]])))

stackDepth :: Maybe S.StackTable -> FilePath -> String -> String -> IO ()
stackDepth table elfPath root budgetText = do
  budget <- maybe (H.failH ("invalid stack budget for " ++ root)) pure (readMaybe budgetText :: Maybe Word32)
  elf <- H.readRegularWith (pure ()) False 0x2000000 elfPath >>= either H.failH pure . E.parseElf
  let inside = inCode (filter E.sectionExecutable (E.elfSections elf))
  path <- either (H.failH . show) pure (maybe (S.stackPath elf inside) (S.stackPathWithTable elf inside) table root)
  forM_ (S.pathFrames path) $ \frame -> putStrLn (show (S.frameBytes frame) ++ " " ++ S.frameSymbol frame)
  putStrLn (root ++ ": " ++ show (S.pathBytes path) ++ " of " ++ show budget ++ " owned stack bytes")
  H.ensure (S.pathBytes path <= budget) "owned stack budget exceeded"

callbacks :: FilePath -> FilePath -> IO ()
callbacks declarationPath elfPath = do
  declaration <- H.readRegularWith (pure ()) False 0x100000 declarationPath
    >>= \bytes -> either H.failH pure (eitherDecodeStrict' bytes >>= parseEither C.parseCallbackStacks)
  elf <- H.readRegularWith (pure ()) False 0x2000000 elfPath >>= either H.failH pure . E.parseElf
  depths <- either H.failH pure (C.callbackDepths elf (inCode (filter E.sectionExecutable (E.elfSections elf))) declaration)
  forM_ depths $ \depth -> putStrLn (C.callbackSymbol depth ++ " on " ++ C.callbackStack depth ++ ": "
    ++ show (C.callbackOwned depth) ++ " of " ++ show (C.callbackAllowed depth) ++ " owned stack bytes")
  let exceeded = [C.callbackSymbol depth ++ " on " ++ C.callbackStack depth | depth <- depths, not (C.fits depth)]
  unless (null exceeded) (H.failH ("owned callbacks exceed the stacks that run them: " ++ unwords exceeded))

main :: IO ()
main = do
  getArgs >>= \case
    ["--callback-stacks", declaration, elf] -> callbacks declaration elf
    ["--stack-depth", elf, root, budget] -> stackDepth Nothing elf root budget
    ["--stack-depth", "--stack-table", file, elf, root, budget] ->
      readTable file >>= \table -> stackDepth (Just table) elf root budget
    ["--stack-inventory", elf, root, output] -> inventory Nothing elf root output
    ["--stack-inventory", "--stack-table", file, elf, root, output] ->
      readTable file >>= \table -> inventory (Just table) elf root output
    "--stack-table" : file : arguments -> readTable file >>= \table -> admit (Just table) arguments
    arguments -> admit Nothing arguments
  where
    admit table (allowlistPath : elfPath : bodyPath : rest@(_ : _ : _ : _)) | odd (length rest) = do
      entries <- forM (pairs (init rest)) $ \(entryName, budgetText) -> case readMaybe budgetText :: Maybe Integer of
        Just value | value >= 0 && value <= toInteger (maxBound :: Word32) -> pure (EntryName entryName, OwnedStackBudget (fromInteger value))
        _ -> H.failH ("invalid stack budget for " ++ entryName)
      check table allowlistPath elfPath bodyPath entries (last rest)
    admit _ _ = H.failH "usage: check-fixed-image [--stack-table TABLE] ALLOWLIST ELF BODY ENTRY STACK_BYTES [ENTRY STACK_BYTES ...] OUTPUT_JSON | check-fixed-image --stack-inventory [--stack-table TABLE] ELF ROOT OUTPUT_JSON | check-fixed-image --stack-depth [--stack-table TABLE] ELF ROOT STACK_BYTES | check-fixed-image --callback-stacks DECLARATION ELF"
    pairs (name : budget : more) = (name, budget) : pairs more
    pairs _ = []

check :: Maybe S.StackTable -> FilePath -> FilePath -> FilePath -> [(EntryName, OwnedStackBudget)] -> FilePath -> IO ()
check table allowlistPath elfPath bodyPath entries output = do
  allowlist <- H.readRegularWith (pure ()) False 0x100000 allowlistPath >>= either H.failH pure . A.parseAllowlist
  elfBytes <- H.readRegularWith (pure ()) False 0x2000000 elfPath
  elf <- either H.failH pure (E.parseElf elfBytes)
  body <- H.readRegularWith (pure ()) False (fromIntegral (imageLimit - imageBase - headerBytes)) bodyPath
  let symbol name = case [E.symbolValue value | value <- E.elfSymbols elf, E.symbolName value == name, E.symbolSection value /= E.Undefined] of
        [value] -> pure value
        _ -> H.failH ("missing or duplicate fixed symbol " ++ name)
      pathFor = maybe (S.stackPath elf inside) (S.stackPathWithTable elf inside) table
      end = sectionEnd
      (published, allocated) = fixedSections elf
      sections = sortOn E.sectionAddress (published ++ allocated)
      backed = filter ((== 1) . E.sectionType) allocated
      code = filter E.sectionExecutable allocated
      inside = inCode code
  first <- symbol "__fixed_body_start"
  lastByte <- symbol "__fixed_body_end"
  bssFirst <- symbol "__fixed_bss_start"
  bssLast <- symbol "__fixed_bss_end"
  _ <- either H.failH pure (makeRecord (BuildId 0) (BodyBounds first lastByte) (Bss bssFirst bssLast) body)
  H.ensure (not (null backed) && not (null code) && minimum (map E.sectionAddress backed) == first
    && maximum (map end backed) == toInteger lastByte) "fixed file sections do not cover body bounds"
  forM_ allocated $ \section -> do
    H.ensure (E.sectionAddress section >= first && end section <= toInteger imageLimit
      && E.sectionType section `elem` [1,8]
      && not (E.sectionWritable section && E.sectionExecutable section)) "fixed section leaves layout or has invalid permissions"
    if E.sectionType section == 8 then
      H.ensure (E.sectionAddress section >= bssFirst && end section <= toInteger bssLast
        && not (E.sectionExecutable section)) "fixed NOBITS section leaves BSS"
    else do
      H.ensure (end section <= toInteger lastByte) "fixed file section leaves body"
      forM_ [0 .. toInteger (E.sectionSize section) - 1] $ \offset -> do
        let address = E.sectionAddress section + fromInteger offset
        H.ensure (E.byteAt elf address == Just (B.index body (fromIntegral (address-first)))) "body bytes differ from ELF link"
  forM_ published $ \section -> do
    H.ensure (E.sectionType section == 1 && not (E.sectionWritable section)
      && E.sectionAddress section `mod` 4 == 0 && E.sectionSize section `mod` 4 == 0) "published section is not aligned read-only"
    forM_ [E.sectionAddress section, E.sectionAddress section + 4 .. E.sectionAddress section + E.sectionSize section - 4] $ \address ->
      H.ensure (maybe False (publishedWord inside address) (E.wordAt elf address)) "published word is neither a trap nor a branch into fixed code"
  forM_ (zip sections (drop 1 sections)) $ \(left,right) ->
    H.ensure (end left <= toInteger (E.sectionAddress right)) "fixed sections overlap"
  H.ensure (all (\segment -> not (E.loadSegment segment && E.segmentWritable segment && E.segmentExecutable segment)) (E.elfSegments elf)) "fixed load segment is writable and executable"
  H.ensure (all (\value -> take 2 (E.symbolName value) /= "$t" || not (inside (E.symbolValue value))) (E.elfSymbols elf)) "fixed image contains Thumb code"
  report <- either H.failH pure (A.checkImageInterfaces allowlist elf (A.InterfaceLayout
    (A.AddressRange (imageBase+headerBytes) imageLimit)
    [A.AddressRange (E.sectionAddress section) (fromInteger (end section)) | section <- code]
    (map E.sectionName allocated) []))
  depths <- forM entries $ \(EntryName entryName, OwnedStackBudget budget) ->
    either (\refusal -> H.failH (entryName ++ ": " ++ show refusal)) (\path -> pure (entryName, path, budget))
      (pathFor entryName)
  bodyDigest <- H.sha256 body
  elfDigest <- H.sha256 elfBytes
  B.writeFile output (L.toStrict (encode (object
    ["interface" .= A.reportValue report
    ,"entries" .= object [K.fromString name .= object
      ([ K.fromString (fieldName "owned_stack_bytes" "stack_bytes") .= S.pathBytes path
      , K.fromString (fieldName "owned_stack_budget" "stack_budget") .= budget
      , "worst_path" .= [object ["symbol" .= S.frameSymbol frame, "entry" .= S.frameEntry frame, "bytes" .= S.frameBytes frame]
                        | frame <- S.pathFrames path]])
      | (name, path, budget) <- depths]
    ,"body_sha256" .= bodyDigest, "elf_sha256" .= elfDigest])))
  mapM_ (putStrLn . A.renderFinding) (A.violations report)
  H.ensure (null (A.violations report)) "fixed image interface admission failed"
  forM_ depths $ \(name, path, budget) -> putStrLn (name ++ ": " ++ show (S.pathBytes path) ++ " of " ++ show budget ++ " owned stack bytes")
  let exceeded = [name | (name, path, budget) <- depths, S.pathBytes path > budget]
  unless (null exceeded) (H.failH ("fixed image owned stack budget exceeded: " ++ unwords exceeded))
  putStrLn ("fixed image admitted: " ++ show (A.reportInstructions report) ++ " instructions, "
    ++ show (A.reportProvenBranches report) ++ " direct transfers, " ++ show (length depths) ++ " entries")
 where
  fieldName direct declared = maybe direct (const declared) table

-- | A published word is the linker trap fill (UDF, 0xe7f000f0) or an unconditional A32 B whose
-- target is fixed code.
publishedWord :: (Word32 -> Bool) -> Word32 -> Word32 -> Bool
publishedWord fixedCode address word
  | word == 0xe7f000f0 = True
  | word .&. 0xff000000 == 0xea000000 = fixedCode (address + 8 + offset)
  | otherwise = False
  where
    offset = fromIntegral ((fromIntegral ((word .&. 0x00ffffff) `shiftL` 8) :: Int32) `shiftR` 6) :: Word32
