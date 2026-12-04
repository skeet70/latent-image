{-# LANGUAGE OverloadedStrings #-}
module Main where

import qualified ArmElf as E
import qualified BankAllowlist as A
import Control.Monad (forM, forM_, unless)
import Data.Aeson (encode, object, (.=))
import qualified Data.Aeson.Key as K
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

main :: IO ()
main = do
  arguments <- getArgs
  case arguments of
    allowlistPath : elfPath : bodyPath : rest@(_ : _ : _ : _) | odd (length rest) -> do
      entries <- forM (pairs (init rest)) $ \(entryName, budgetText) -> case readMaybe budgetText :: Maybe Integer of
        Just value | value >= 0 && value <= toInteger (maxBound :: Word32) -> pure (EntryName entryName, OwnedStackBudget (fromInteger value))
        _ -> H.failH ("invalid owned stack budget for " ++ entryName)
      check allowlistPath elfPath bodyPath entries (last rest)
    _ -> H.failH "usage: check-fixed-image ALLOWLIST ELF BODY ENTRY OWNED_STACK_BYTES [ENTRY OWNED_STACK_BYTES ...] OUTPUT_JSON"
  where
    pairs (name : budget : more) = (name, budget) : pairs more
    pairs _ = []

check :: FilePath -> FilePath -> FilePath -> [(EntryName, OwnedStackBudget)] -> FilePath -> IO ()
check allowlistPath elfPath bodyPath entries output = do
  allowlist <- H.readRegularWith (pure ()) False 0x100000 allowlistPath >>= either H.failH pure . A.parseAllowlist
  elfBytes <- H.readRegularWith (pure ()) False 0x2000000 elfPath
  elf <- either H.failH pure (E.parseElf elfBytes)
  body <- H.readRegularWith (pure ()) False (fromIntegral (imageLimit - imageBase - headerBytes)) bodyPath
  let symbol name = case [E.symbolValue value | value <- E.elfSymbols elf, E.symbolName value == name, E.symbolSection value /= E.Undefined] of
        [value] -> pure value
        _ -> H.failH ("missing or duplicate fixed symbol " ++ name)
      sections = sortOn E.sectionAddress (filter E.sectionAllocated (E.elfSections elf))
      end section = toInteger (E.sectionAddress section) + toInteger (E.sectionSize section)
      -- Sections wholly outside the fixed image are publications over stock code, not body.
      (published, allocated) = partition (\section -> end section <= toInteger imageBase || E.sectionAddress section >= imageLimit) sections
      backed = filter ((== 1) . E.sectionType) allocated
      code = filter E.sectionExecutable allocated
      inside address = any (\section -> E.sectionAddress section <= address && toInteger address < end section) code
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
      (S.stackPath elf inside entryName)
  bodyDigest <- H.sha256 body
  elfDigest <- H.sha256 elfBytes
  B.writeFile output (L.toStrict (encode (object
    ["interface" .= A.reportValue report
    ,"entries" .= object [K.fromString name .= object
      [ "owned_stack_bytes" .= S.pathBytes path, "owned_stack_budget" .= budget
      , "worst_path" .= [object ["symbol" .= S.frameSymbol frame, "entry" .= S.frameEntry frame, "bytes" .= S.frameBytes frame]
                        | frame <- S.pathFrames path]]
      | (name, path, budget) <- depths]
    ,"body_sha256" .= bodyDigest, "elf_sha256" .= elfDigest])))
  mapM_ (putStrLn . A.renderFinding) (A.violations report)
  H.ensure (null (A.violations report)) "fixed image interface admission failed"
  forM_ depths $ \(name, path, budget) -> putStrLn (name ++ ": " ++ show (S.pathBytes path) ++ " of " ++ show budget ++ " owned stack bytes")
  let exceeded = [name | (name, path, budget) <- depths, S.pathBytes path > budget]
  unless (null exceeded) (H.failH ("fixed image owned stack budget exceeded: " ++ unwords exceeded))
  putStrLn ("fixed image admitted: " ++ show (A.reportInstructions report) ++ " instructions, "
    ++ show (A.reportProvenBranches report) ++ " direct transfers, " ++ show (length depths) ++ " entries")

-- | A published word is the linker trap fill (UDF, 0xe7f000f0) or an unconditional A32 B whose
-- target is fixed code.
publishedWord :: (Word32 -> Bool) -> Word32 -> Word32 -> Bool
publishedWord fixedCode address word
  | word == 0xe7f000f0 = True
  | word .&. 0xff000000 == 0xea000000 = fixedCode (address + 8 + offset)
  | otherwise = False
  where
    offset = fromIntegral ((fromIntegral ((word .&. 0x00ffffff) `shiftL` 8) :: Int32) `shiftR` 6) :: Word32
