{-# LANGUAGE OverloadedStrings #-}

-- | The owned subsystems a linked bank image contains, from its symbol list (`nm -S
-- --defined-only`): a subsystem is linked when the image defines a symbol of one of its crates
-- (Rust v0 or legacy mangling) or one of its named symbols, and its entry points are the
-- image's global unmangled text symbols it names. Absolute (stock address) symbols count for
-- nothing. Every crate and every global unmangled symbol the image defines must belong to a
-- subsystem of the manifest (`bank-contents.json`), so the list is complete. The manifest also
-- lists the image's staged variants, each with what it changes and the difference a session
-- route must show against the image.
module Main (main) where

import Data.Aeson (FromJSON (..), eitherDecodeFileStrict, encodeFile, object, withObject, (.:), (.=))
import Data.Char (isAlphaNum, isDigit)
import Data.List (isPrefixOf, nub, sort)
import qualified Data.Map.Strict as Map
import System.Environment (getArgs)
import System.Exit (die)

data Subsystem = Subsystem
  { subsystemName :: String
  , subsystemLanded :: String
  , subsystemCrates :: [String]
  , subsystemSymbols :: [String]
  }

instance FromJSON Subsystem where
  parseJSON = withObject "subsystem" $ \o ->
    Subsystem <$> o .: "subsystem" <*> o .: "landed" <*> o .: "crates" <*> o .: "symbols"

data Variant = Variant
  { variantSuffix :: String
  , variantChange :: String
  , variantExpected :: String
  }

instance FromJSON Variant where
  parseJSON = withObject "variant" $ \o ->
    Variant <$> o .: "suffix" <*> o .: "change" <*> o .: "expected"

-- | A change made after the image's feature set was frozen (a defect fix, an approved exception or
-- a host-only tool batch), with its reason.
data Fix = Fix {fixChange :: String, fixReason :: String}

instance FromJSON Fix where
  parseJSON = withObject "fix" $ \o -> Fix <$> o .: "change" <*> o .: "reason"

-- | The image's status statement, rendered first.
data Manifest = Manifest String [Subsystem] [Variant] String [Fix]

instance FromJSON Manifest where
  parseJSON = withObject "manifest" $ \o ->
    Manifest <$> o .: "status" <*> o .: "subsystems" <*> o .: "variants" <*> o .: "frozen" <*> o .: "fixes"

data Symbol = Symbol {symbolType :: Char, symbolName :: String}

-- | Crates every Rust image carries; they belong to no subsystem.
toolchainCrates :: [String]
toolchainCrates = ["core", "compiler_builtins", "___rust"]

parseSymbols :: String -> [Symbol]
parseSymbols = concatMap entry . lines
  where
    entry line = case words line of
      [_, _, [kind], name] -> [Symbol kind name]
      [_, [kind], name] -> [Symbol kind name]
      _ -> []

-- | The crate of a mangled name: the first crate root of a v0 name (`C`, optional
-- `s<disambiguator>_`, decimal length, identifier) or the first component of a legacy one.
crateOf :: String -> Maybe String
crateOf name
  | "_ZN" `isPrefixOf` name = identifier (drop 3 name)
  | "_R" `isPrefixOf` name = v0 (drop 2 name)
  | otherwise = Nothing
  where
    identifier text = case span isDigit text of
      (digits@(_ : _), rest) -> let n = read digits in if n > 0 && length (take n rest) == n then Just (take n rest) else Nothing
      _ -> Nothing
    v0 [] = Nothing
    v0 ('C' : rest) = case identifier (disambiguated rest) of
      Just crate -> Just crate
      Nothing -> v0 rest
    v0 (_ : rest) = v0 rest
    disambiguated ('s' : rest) = case span isAlphaNum rest of
      (_, '_' : after) -> after
      _ -> 's' : rest
    disambiguated rest = rest

owned :: Symbol -> Bool
owned symbol = symbolType symbol `notElem` ("Aa" :: String)

globalUnmangled :: Symbol -> Bool
globalUnmangled symbol =
  symbolType symbol `elem` ("TDRB" :: String) && crateOf (symbolName symbol) == Nothing && not ("__" `isPrefixOf` symbolName symbol)

data Report = Report
  { status :: String
  , linked :: [(Subsystem, [(String, Int)], [String], [String])]
  , notLinked :: [Subsystem]
  , unclaimedCrates :: [String]
  , unclaimedSymbols :: [String]
  , variants :: [Variant]
  , frozen :: String
  , fixes :: [Fix]
  }

report :: Manifest -> [Symbol] -> Report
report (Manifest statement subsystems staged frozenAt fixed) symbols =
  Report
    { status = statement
    , linked = [row | row@(_, _, _, _) <- rows, present row]
    , notLinked = [subsystem | row@(subsystem, _, _, _) <- rows, not (present row)]
    , unclaimedCrates = [crate | crate <- Map.keys crateCounts, crate `notElem` toolchainCrates ++ concatMap subsystemCrates subsystems]
    , unclaimedSymbols = sort [symbolName symbol | symbol <- ownedSymbols, globalUnmangled symbol, not (any (named symbol) subsystems)]
    , variants = staged
    , frozen = frozenAt
    , fixes = fixed
    }
  where
    ownedSymbols = filter owned symbols
    crateCounts = Map.fromListWith (+) [(crate, 1 :: Int) | Just crate <- map (crateOf . symbolName) ownedSymbols]
    named symbol subsystem = any (`isPrefixOf` symbolName symbol) (subsystemSymbols subsystem)
    rows =
      [ ( subsystem
        , [(crate, count) | crate <- subsystemCrates subsystem, Just count <- [Map.lookup crate crateCounts]]
        , nub [symbolName symbol | symbol <- ownedSymbols, named symbol subsystem]
        , nub [symbolName symbol | symbol <- ownedSymbols, symbolType symbol == 'T', globalUnmangled symbol, named symbol subsystem]
        )
      | subsystem <- subsystems
      ]
    present (_, crates, names, _) = not (null crates) || not (null names)

render :: Report -> String
render result =
  unlines $
    [ status result
    , ""
    , "## Owned subsystems the image links"
    , ""
    , "| Subsystem | Landed as | Crates (symbols) | Entry points |"
    , "|---|---|---|---|"
    ]
      ++ [ "| " ++ subsystemName subsystem ++ " | `" ++ subsystemLanded subsystem ++ "` | " ++ crateList crates ++ " | " ++ entryList entries ++ " |"
         | (subsystem, crates, _, entries) <- linked result
         ]
      ++ [ ""
         , "## Landed owned subsystems with no code or data in the image"
         , ""
         , "| Subsystem | Landed as |"
         , "|---|---|"
         ]
      ++ ["| " ++ subsystemName subsystem ++ " | `" ++ subsystemLanded subsystem ++ "` |" | subsystem <- notLinked result]
      ++ [ ""
         , "## Staged variants"
         , ""
         , "| Variant | Change | Expected difference on a session route |"
         , "|---|---|---|"
         ]
      ++ ["| `" ++ variantSuffix variant ++ "` | " ++ variantChange variant ++ " | " ++ variantExpected variant ++ " |" | variant <- variants result]
      ++ [ ""
         , "## Changes since the frozen feature set (" ++ frozen result ++ ")"
         , ""
         , "| Change | Reason |"
         , "|---|---|"
         ]
      ++ ["| " ++ fixChange fix ++ " | " ++ fixReason fix ++ " |" | fix <- fixes result]
  where
    crateList [] = "none (named symbols only)"
    crateList crates = commas ["`" ++ crate ++ "` (" ++ show count ++ ")" | (crate, count) <- crates]
    entryList [] = "none"
    entryList entries =
      show (length entries) ++ ": " ++ commas (map (\entry -> "`" ++ entry ++ "`") (take 6 entries)) ++ (if length entries > 6 then ", ..." else "")
    commas = foldr1 (\a b -> a ++ ", " ++ b)

complete :: Report -> IO ()
complete result = do
  case unclaimedCrates result of
    [] -> pure ()
    crates -> die ("crates the manifest does not place: " ++ unwords crates)
  case unclaimedSymbols result of
    [] -> pure ()
    names -> die ("global symbols the manifest does not place: " ++ unwords names)

main :: IO ()
main = do
  arguments <- getArgs
  case arguments of
    ["render", manifestPath, symbolsPath, jsonPath, markdownPath] -> do
      result <- load manifestPath symbolsPath
      complete result
      writeFile markdownPath (render result)
      encodeFile jsonPath $
        object
          [ "linked"
              .= [ object
                     [ "subsystem" .= subsystemName subsystem
                     , "landed" .= subsystemLanded subsystem
                     , "crates" .= [object ["crate" .= crate, "symbols" .= count] | (crate, count) <- crates]
                     , "named_symbols" .= names
                     , "entry_points" .= entries
                     ]
                 | (subsystem, crates, names, entries) <- linked result
                 ]
          , "not_linked" .= [object ["subsystem" .= subsystemName subsystem, "landed" .= subsystemLanded subsystem] | subsystem <- notLinked result]
          ]
    ["check", manifestPath, symbolsPath, expectedPath] -> do
      result <- load manifestPath symbolsPath
      complete result
      expected <- readFile expectedPath
      if render result == expected then pure () else die (expectedPath ++ " differs from the image's contents:\n" ++ render result)
    _ -> die "usage: bank-contents render MANIFEST SYMBOLS OUT_JSON OUT_MD | check MANIFEST SYMBOLS EXPECTED_MD"
  where
    load manifestPath symbolsPath = do
      manifest <- eitherDecodeFileStrict manifestPath >>= either (die . ("manifest: " ++)) pure
      symbols <- parseSymbols <$> readFile symbolsPath
      pure (report manifest symbols)
