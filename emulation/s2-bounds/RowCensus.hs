{-# LANGUAGE OverloadedStrings #-}
-- | Classifies G2Scan's references into S2's published extents by the target's bytes, and adds the
-- movw/movt and pc-relative address formations G2Scan does not decode.
-- Arguments: rows.tsv (name entry low high kind), refs.tsv (G2Scan output), images.txt (base path),
-- code.txt (start end), function-ranges.json (x70view), published.txt (one address per line).
module Main (main) where

import qualified A32
import qualified Data.Aeson as J
import Data.Aeson.Types (parseEither)
import Data.Bits (shiftL, (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import Data.List (find, sortOn)
import qualified Data.Map.Strict as M
import Data.Maybe (mapMaybe)
import qualified Data.Set as S
import Data.Word (Word32)
import Numeric (readHex, showHex)
import Replacement.StartupArtifact.StackBounds (Segment (..), addressFormations)
import System.Environment (getArgs)

data Row = Row {rowName :: String, rowEntry :: Word32, rowLow :: Word32, rowHigh :: Word32, rowKind :: String}

data Ref = Ref {refKind :: String, refSite :: Word32, refWord :: Word32, refTarget :: Word32, refLive :: Bool}

hex :: Word32 -> String
hex v = "0x" ++ showHex v ""

readAddress :: String -> Word32
readAddress text = case text of
  '0' : 'x' : digits -> fst (head (readHex digits))
  _ -> read text

word32 :: B.ByteString -> Int -> Word32
word32 bytes at = foldr (\i acc -> acc `shiftL` 8 .|. fromIntegral (B.index bytes (at + i))) 0 [0 .. 3]

main :: IO ()
main = do
  rowsPath : refsPath : imagesPath : codePath : rangesPath : publishedPath : rest <- getArgs
  -- Optional DISPOSITIONS file: "SITE TARGET NAME" per disposed reference into a retired row.
  dispositions <- case rest of
    [path] -> M.fromList . mapMaybe parseDisposition . lines <$> readFile path
    _ -> pure M.empty
  rows <- mapMaybe parseRow . lines <$> readFile rowsPath
  refs <- mapMaybe parseRef . lines <$> readFile refsPath
  specs <- mapMaybe parseImage . lines <$> readFile imagesPath
  segments <- mapM (\(base, path) -> Segment base <$> B.readFile path) specs
  codes <- mapMaybe parseCode . lines <$> readFile codePath
  published <- S.fromList . map readAddress . filter (not . null) . lines <$> readFile publishedPath
  rangesValue <- J.eitherDecodeFileStrict' rangesPath >>= either fail pure
  let functionRow = J.withObject "function" (\f -> (,) <$> f J..: "address" <*> f J..: "size")
      functionRows = J.withObject "ranges" (\o -> o J..: "functions" >>= mapM functionRow)
  starts <- either fail pure (parseEither functionRows rangesValue) :: IO [(Word32, Word32)]
  let functionStarts = S.fromList (map fst starts)
      functionOf address = find (\(start, size) -> start <= address && address < start + size) starts
      wordAt address = case [word32 bytes (fromIntegral (address - base)) | Segment base bytes <- segments, base <= address, toInteger address + 4 <= toInteger base + toInteger (B.length bytes)] of
        word : _ -> Just word
        [] -> Nothing
      inCode address = any (\(low, high) -> low <= address && address < high) codes
      rowOf address = find (\row -> rowLow row <= address && address < rowHigh row) rows
      -- Push of lr: `stmdb sp!, {..., lr}` or `str lr, [sp, #-4]!`.
      pushesLink address = case wordAt address of
        Just word -> case A32.decode address word of
          A32.StoreMultiple _ base A32.DecrementBefore True registers -> base == A32.sp && A32.lr `elem` registers
          A32.Store _ A32.Word rt base (A32.OffsetImmediate (-4)) A32.PreIndexed -> rt == A32.lr && base == A32.sp
          _ -> False
        Nothing -> False
      classify target
        | target `mod` 4 /= 0 = "not-a32-address"
        | S.member target published = "published-entry"
        | pushesLink target || S.member target functionStarts = "function-start"
        | otherwise = "same-function-block"
      codeWords = [(base + fromIntegral offset, word32 bytes offset) | Segment base bytes <- segments, offset <- [0, 4 .. B.length bytes - 4], inCode (base + fromIntegral offset)]
      literalLoads = M.fromListWith (++)
        [ (literal, [site]) | (site, word) <- codeWords
        , A32.Load _ A32.Word False _ base (A32.OffsetImmediate offset) A32.OffsetOnly <- [A32.decode site word]
        , base == A32.pc, let literal = fromIntegral (toInteger site + 8 + toInteger offset) ]
      inAnyRow value = maybe False (\row -> value /= rowEntry row) (rowOf value)
      codeSegments = [Segment base bytes | Segment base bytes <- segments, inCode base || any (\(low, _) -> base <= low && low < base + fromIntegral (B.length bytes)) codes]
      literalSites = S.fromList [(refSite ref, refTarget ref) | ref <- refs]
      formations = [ Ref "formation" site value value True
                   | (site, value) <- addressFormations codeSegments [] inAnyRow, inCode site
                   , not (S.member (site, value) literalSites)
                   , maybe False (\row -> site < rowLow row || site >= rowHigh row) (rowOf value) ]
      allRefs = refs ++ formations
      describe ref = case rowOf (refTarget ref) of
        Nothing -> Nothing
        Just row ->
          let target = refTarget ref
              cls = classify target
              disposition = M.lookup (refSite ref, target) dispositions
              -- A retired run holds udf: an aligned non-entry target inside it is a hazard unless disposed by name.
              retiredInterior = rowKind row == "retired" && target `mod` 4 == 0 && cls /= "published-entry"
              hazard = (cls == "same-function-block" && rowKind row == "entry") || (retiredInterior && disposition == Nothing)
              loads = M.findWithDefault [] (refSite ref) literalLoads
           in Just (J.object
                [ "row" J..= rowName row, "row_entry" J..= hex (rowEntry row), "row_kind" J..= rowKind row
                , "kind" J..= refKind ref, "site" J..= hex (refSite ref), "word" J..= hex (refWord ref)
                , "site_in_code" J..= refLive ref, "target" J..= hex target, "offset" J..= (target - rowLow row)
                , "class" J..= (cls :: String), "hazard" J..= hazard, "disposition" J..= disposition
                , "site_ascii" J..= all (\byte -> byte == 0 || (byte >= 0x20 && byte < 0x7f)) [fromIntegral ((refWord ref `div` (256 ^ k)) `mod` 256) :: Int | k <- [0 .. 3 :: Int]]
                , "target_word" J..= fmap hex (wordAt target)
                , "site_function" J..= fmap (\(start, size) -> [hex start, hex (start + size)]) (functionOf (refSite ref))
                , "target_function" J..= fmap (\(start, size) -> [hex start, hex (start + size)]) (functionOf target)
                , "literal_loaded_by" J..= map hex loads ])
      described = mapMaybe describe (sortOn refSite allRefs)
      -- Control: references to each row's own address, which G2Scan leaves out.
      own = S.fromList [if rowKind row == "entry" then rowEntry row else rowLow row | row <- rows]
      ownBranches = [(target, site) | (site, word) <- codeWords, A32.Branch _ _ target <- [A32.decode site word], S.member target own]
      ownLiterals = [(word, site) | Segment base bytes <- segments, offset <- [0, 4 .. B.length bytes - 4]
                    , let word = word32 bytes offset, let site = base + fromIntegral offset, S.member word own]
      ownFormations = [(value, site) | (site, value) <- addressFormations codeSegments [] (`S.member` own), inCode site
                      , not (S.member value (S.fromList [w | (w, s) <- ownLiterals, s == site]))]
      count pairs address = length [() | (target, _) <- pairs, target == address]
      control = [J.object ["row" J..= rowName row, "address" J..= hex address, "branches" J..= count ownBranches address
                          , "literal_words" J..= count ownLiterals address, "formations" J..= count ownFormations address]
                | row <- rows, let address = if rowKind row == "entry" then rowEntry row else rowLow row]
  L.putStr (J.encode (J.object ["references" J..= described, "formations" J..= length formations, "g2scan_rows" J..= length refs
    , "own_address_references" J..= control]) <> "\n")
  where
    parseRow line = case words line of
      [name, entry, low, high, kind] -> Just (Row name (readAddress entry) (readAddress low) (readAddress high) kind)
      _ -> Nothing
    parseRef line = case splitTabs line of
      (kind : _ : site : word : _ : target : _ : _ : live : _) -> Just (Ref kind (readAddress site) (readAddress word) (readAddress target) (live == "live"))
      _ -> Nothing
    parseDisposition line = case words line of
      site : target : name -> Just ((readAddress site, readAddress target), unwords name)
      _ -> Nothing
    parseImage line = case words line of
      [base, path] -> Just (readAddress base, path)
      _ -> Nothing
    parseCode line = case words line of
      (a : b : _) -> Just (readAddress a, readAddress b)
      _ -> Nothing
    splitTabs text = case break (== '\t') text of
      (field, []) -> [field]
      (field, _ : rest) -> field : splitTabs rest
