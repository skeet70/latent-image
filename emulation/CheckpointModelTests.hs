{-# LANGUAGE OverloadedStrings #-}

-- | Checks emulation/fujimod-xm1-host-only.txt, the crate sources the FujiMod checkpoint
-- model id leaves out: each listed source exists, and no other source references one.
module Main (main) where

import Control.Monad (filterM, forM, unless)
import qualified Data.ByteString as B
import Data.Char (isAlphaNum)
import Data.List (sort)
import qualified Data.Map.Strict as Map
import qualified Data.Set as Set
import qualified Data.Text as T
import Data.Text.Encoding (decodeUtf8)
import System.Directory (doesDirectoryExist, listDirectory)
import System.Exit (exitFailure)
import System.FilePath (dropExtension, normalise, takeDirectory, takeFileName, (</>))

sourceRoot, listFile :: FilePath
sourceRoot = "emulation/fujimod-xm1/src"
listFile = "emulation/fujimod-xm1-host-only.txt"

-- | Sources keyed by their path under src/.
type Tree = Map.Map FilePath T.Text

-- | A referring source and the listed source it references.
data Violation = Violation FilePath FilePath
  deriving (Eq, Ord, Show)

-- | References from sources outside `listed` to sources in it.
violations :: Set.Set FilePath -> Tree -> [Violation]
violations listed tree =
  [ Violation file target
  | (file, text) <- Map.toList tree
  , not (Set.member file listed)
  , target <- Set.toList (references tree file text)
  , Set.member target listed
  ]

-- | Sources a file can reach through `crate::`, `fujimod_xm1::`, `super::` and `mod`
-- declarations, over-approximated by name.
references :: Tree -> FilePath -> T.Text -> Set.Set FilePath
references tree file text = Set.fromList (filter (`Map.member` tree) candidates)
  where
    candidates =
      concatMap topLevel (concatMap (heads . snd) (occurrences "crate::" text ++ occurrences "fujimod_xm1::" text))
        ++ concatMap superTargets (occurrences "super::" text)
        ++ concatMap declared (declarations text)
    topLevel name = [T.unpack name ++ ".rs", T.unpack name </> "mod.rs"] ++ ["lib.rs" | name `elem` inlineLibModules]
    superTargets (_, rest) = case ident (dropSupers rest) of
      name | T.null name -> []
           | otherwise -> topLevel name ++ [normalise (takeDirectory file </> T.unpack name ++ ".rs")]
    declared (Nothing, name) = [moduleDirectory </> T.unpack name ++ ".rs", moduleDirectory </> T.unpack name </> "mod.rs"]
    declared (Just path, _) = [normalise (takeDirectory file </> T.unpack path)]
    moduleDirectory
      | takeFileName file == "mod.rs" = takeDirectory file
      | otherwise = dropExtension file
    inlineLibModules = maybe [] inlineModules (Map.lookup "lib.rs" tree)

-- | Each match of `prefix` not preceded by an identifier character, with the text before
-- and after it.
occurrences :: T.Text -> T.Text -> [(T.Text, T.Text)]
occurrences prefix text =
  [ (before, T.drop (T.length prefix) match)
  | (before, match) <- T.breakOnAll prefix text
  , T.null before || not (identChar (T.last before))
  ]

-- | The first path segment after a `::`, or of each item of a `{...}` group.
heads :: T.Text -> [T.Text]
heads rest = case T.uncons rest of
  Just ('{', inner) -> filter (not . T.null) (map (ident . T.stripStart) (groupItems inner))
  _ -> [ident rest]

-- | The top-level comma-separated items of a group, up to its closing brace.
groupItems :: T.Text -> [T.Text]
groupItems = go (0 :: Int) T.empty
  where
    go depth current text = case T.uncons text of
      Nothing -> [current]
      Just ('}', rest) | depth == 0 -> [current]
                       | otherwise -> go (depth - 1) (T.snoc current '}') rest
      Just ('{', rest) -> go (depth + 1) (T.snoc current '{') rest
      Just (',', rest) | depth == 0 -> current : go depth T.empty rest
      Just (c, rest) -> go depth (T.snoc current c) rest

dropSupers :: T.Text -> T.Text
dropSupers text = maybe text dropSupers (T.stripPrefix "super::" text)

ident :: T.Text -> T.Text
ident = T.takeWhile identChar

identChar :: Char -> Bool
identChar c = isAlphaNum c || c == '_'

-- | Out-of-line `mod` declarations, each with its `#[path]` when one precedes it.
declarations :: T.Text -> [(Maybe T.Text, T.Text)]
declarations text = go Nothing (map T.strip (T.lines text))
  where
    go _ [] = []
    go path (line : rest)
      | Just attribute <- T.stripPrefix "#[path = \"" line = go (Just (T.takeWhile (/= '"') attribute)) rest
      | Just name <- outOfLine line = (path, name) : go Nothing rest
      | otherwise = go Nothing rest
    outOfLine line = do
      afterMod <- T.stripPrefix "mod " (dropVisibility line)
      let name = ident afterMod
      unless (not (T.null name) && T.isPrefixOf ";" (T.stripStart (T.drop (T.length name) afterMod))) Nothing
      pure name

-- | Inline `mod NAME {` blocks.
inlineModules :: T.Text -> [T.Text]
inlineModules text =
  [ name
  | line <- map (dropVisibility . T.strip) (T.lines text)
  , Just afterMod <- [T.stripPrefix "mod " line]
  , let name = ident afterMod
  , not (T.null name)
  , T.isPrefixOf "{" (T.stripStart (T.drop (T.length name) afterMod))
  ]

dropVisibility :: T.Text -> T.Text
dropVisibility line = case T.stripPrefix "pub" line of
  Just rest | Just inner <- T.stripPrefix "(" rest -> T.stripStart (T.drop 1 (T.dropWhile (/= ')') inner))
            | otherwise -> T.stripStart rest
  Nothing -> line

check :: String -> Bool -> IO Bool
check name ok = do
  unless ok (putStrLn ("FAIL " ++ name))
  pure ok

synthetic :: IO [Bool]
synthetic = sequence
  [ check "a brace group's later item is a reference" $
      violations (Set.fromList ["c.rs"]) (Map.fromList
        [("a.rs", "use crate::{b::{X, Y}, c};"), ("b.rs", ""), ("c.rs", "")])
        == [Violation "a.rs" "c.rs"]
  , check "a super chain from a child module reaches a top-level module" $
      violations (Set.fromList ["d.rs"]) (Map.fromList
        [("a.rs", "mod x;"), ("a/x.rs", "fn f() { super::super::d::run() }"), ("d.rs", "")])
        == [Violation "a/x.rs" "d.rs"]
  , check "an out-of-line child module is a reference" $
      violations (Set.fromList ["a/helper.rs"]) (Map.fromList [("a.rs", "pub(crate) mod helper;"), ("a/helper.rs", "")])
        == [Violation "a.rs" "a/helper.rs"]
  , check "a #[path] child module is a reference" $
      violations (Set.fromList ["a_helper.rs"]) (Map.fromList
        [("a.rs", "#[path = \"a_helper.rs\"]\nmod helper;"), ("a_helper.rs", "")])
        == [Violation "a.rs" "a_helper.rs"]
  , check "an inline library module counts as lib.rs" $
      violations (Set.fromList ["lib.rs"]) (Map.fromList
        [("lib.rs", "pub mod layout {\n}\nmod a;"), ("a.rs", "use crate::layout::BASE;")])
        == [Violation "a.rs" "lib.rs"]
  , check "listed sources may reference anything, and identifiers merely ending in crate do not count" $
      null (violations (Set.fromList ["tool.rs"]) (Map.fromList
        [("tool.rs", "use crate::model;"), ("model.rs", "let subcrate::tool = 1;")]))
  ]

readUtf8 :: FilePath -> IO T.Text
readUtf8 path = decodeUtf8 <$> B.readFile path

sources :: FilePath -> IO [FilePath]
sources directory = do
  entries <- sort <$> listDirectory (sourceRoot </> directory)
  directories <- filterM (doesDirectoryExist . (sourceRoot </>) . (directory </>)) entries
  nested <- concat <$> mapM (sources . (directory </>)) directories
  pure ([normalise (directory </> entry) | entry <- entries, entry `notElem` directories, take 3 (reverse entry) == "sr."] ++ nested)

main :: IO ()
main = do
  syntheticResults <- synthetic
  paths <- sources ""
  tree <- Map.fromList <$> forM paths (\path -> (,) path <$> readUtf8 (sourceRoot </> path))
  listing <- readUtf8 listFile
  let entries = [T.unpack line | line <- map T.strip (T.lines listing), not (T.null line), not (T.isPrefixOf "#" line)]
      listed = Set.fromList entries
      missing = filter (`Map.notMember` tree) entries
      found = violations listed tree
  sortedOk <- check "the list is sorted and unique" (entries == Set.toAscList listed)
  missingOk <- check ("every listed source exists: " ++ show missing) (null missing)
  mapM_ (\(Violation from to) -> putStrLn ("  " ++ from ++ " references listed " ++ to)) found
  referencesOk <- check "no source outside the list references a listed source" (null found)
  let results = syntheticResults ++ [sortedOk, missingOk, referencesOk]
  if and results
    then putStrLn (show (Map.size tree - Set.size listed) ++ " model sources, " ++ show (Set.size listed) ++ " host-only")
    else exitFailure
